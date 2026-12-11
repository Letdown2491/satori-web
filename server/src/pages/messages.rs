//! Direct messages (#11): NIP-17 conversations from the core, split into
//! Inbox and Requests as desktop's core sorts them, and a thread page to
//! read and answer one. Old NIP-04 messages show too, read only.
//!
//! The core opens new messages on every visit. A bunker or this server's
//! own signer decrypts them in the background; an extension decrypts them
//! in the browser, in batches, so the list waits on hext.js the way an
//! action waits on a signature. Decrypted text lives only in the core's
//! memory, never on disk.

use std::collections::HashMap;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::dms::{Bucket, Conversation, Message};
use satori_core::manager::Profile;
use serde::Deserialize;

use crate::form::Form;
use crate::pages::profile::parse_person;
use crate::render;
use crate::shell::{self, Nav};
use crate::signer::{self, Outcome};
use crate::state::{App, Flash, Shared};

/// How often the server opens new messages on its own, for the dot. Only
/// for signers that answer without you: an extension would ask each time.
const BACKGROUND_SYNC: Duration = Duration::from_secs(5 * 60);
/// The first background sync waits for the account to load.
const FIRST_SYNC: Duration = Duration::from_secs(30);
/// How much of the newest message a conversation row shows.
const PREVIEW_CHARS: usize = 120;
/// The longest message the form takes.
const MAX_TEXT: usize = 8000;

/// Open new messages now and then, so the dot can light without a visit.
pub fn watch(app: Shared) {
    tokio::spawn(async move {
        tokio::time::sleep(FIRST_SYNC).await;
        loop {
            if app.core.pubkey().is_some() && !app.signer.in_browser() {
                let mut rx = app.core.dm_sync();
                while rx.recv().await.is_some() {}
            }
            tokio::time::sleep(BACKGROUND_SYNC).await;
        }
    });
}

#[derive(Deserialize, Default)]
pub struct ListQuery {
    #[serde(default)]
    list: bool,
    #[serde(default)]
    tab: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Inbox,
    Requests,
}

impl Tab {
    fn from(q: &ListQuery) -> Tab {
        match q.tab.as_deref() {
            Some("requests") => Tab::Requests,
            _ => Tab::Inbox,
        }
    }
    fn bucket(self) -> Bucket {
        match self {
            Tab::Inbox => Bucket::Inbox,
            Tab::Requests => Bucket::Requests,
        }
    }
    fn query(self) -> &'static str {
        match self {
            Tab::Inbox => "",
            Tab::Requests => "tab=requests",
        }
    }
}

/// The list's own address, with the tab.
fn list_url(tab: Tab, list: bool) -> String {
    match (tab.query(), list) {
        ("", false) => "/messages".into(),
        ("", true) => "/messages?list=true".into(),
        (q, false) => format!("/messages?{q}"),
        (q, true) => format!("/messages?{q}&list=true"),
    }
}

/// GET /messages: the conversations, opened as the page loads.
pub async fn page(
    State(app): State<Shared>,
    Query(q): Query<ListQuery>,
    headers: HeaderMap,
) -> Response {
    let tab = Tab::from(&q);
    if q.list && shell::is_fragment_request(&headers) {
        return sync(&app, move |app, outcome| {
            placed(list(app, tab, Some(outcome)), "#dm-list")
        })
        .await;
    }
    let body = html! {
        (tabs(&app, tab))
        @if q.list {
            (list(&app, tab, None))
        } @else {
            div id="dm-list" h-get=(list_url(tab, true)) h-trigger="load" h-target="#dm-list" h-swap="outer" {
                (list_body(&app, tab))
                p class="state quiet" { "Checking for new messages…" }
                noscript { p class="state" { a href=(list_url(tab, true)) { "Check for new messages" } } }
            }
        }
        (start_form())
    };
    shell::page(&app, "Messages", Nav::Messages, body)
}

/// Inbox and Requests, with a count of unread requests.
fn tabs(app: &App, tab: Tab) -> Markup {
    let waiting = app
        .core
        .dm_conversations()
        .iter()
        .filter(|c| c.bucket == Bucket::Requests && c.unread)
        .count();
    html! {
        nav class="subtabs" aria-label="Messages" {
            a href=(list_url(Tab::Inbox, false)) aria-current=[(tab == Tab::Inbox).then_some("page")] { "Inbox" }
            a href=(list_url(Tab::Requests, false)) aria-current=[(tab == Tab::Requests).then_some("page")] {
                "Requests"
                @if waiting > 0 { " " span class="count" { (waiting) } }
            }
        }
    }
}

/// Run a sync, carrying the browser's decrypt requests, then `render`.
async fn sync(
    app: &App,
    render: impl FnOnce(&App, Outcome) -> Response + Send + Sync + 'static,
) -> Response {
    signer::dms(app, app.core.dm_sync(), Box::new(render)).await
}

/// The list after a sync, saying so if it didn't finish.
fn list(app: &App, tab: Tab, outcome: Option<Outcome>) -> Markup {
    let note = match outcome {
        Some(Outcome::Failed(why)) => Some(html! {
            p class="state quiet" { "Some new messages couldn't be opened: " (why) " " a href=(list_url(tab, false)) { "Try again" } }
        }),
        Some(Outcome::Slow) => Some(html! {
            p class="state quiet" { "New messages are still being opened. " a href=(list_url(tab, false)) { "Check again" } }
        }),
        _ => None,
    };
    html! {
        div id="dm-list" {
            (list_body(app, tab))
            @if let Some(n) = note { (n) }
        }
    }
}

fn list_body(app: &App, tab: Tab) -> Markup {
    let convs: Vec<Conversation> = app
        .core
        .dm_conversations()
        .into_iter()
        .filter(|c| c.bucket == tab.bucket())
        .collect();
    let profiles = profiles(app, convs.iter().map(|c| c.peer));
    html! {
        @if convs.is_empty() {
            p class="state" {
                @match tab {
                    Tab::Inbox => "No messages yet. Messages from people you follow or have written to show up here.",
                    Tab::Requests => "No requests. Messages from people you don't follow wait here until you answer.",
                }
            }
        }
        @for c in &convs { (row(c, &profiles)) }
    }
}

fn row(c: &Conversation, profiles: &HashMap<PublicKey, Profile>) -> Markup {
    let href = format!("/m/{}", render::npub(&c.peer));
    let name = render::name(&c.peer, profiles);
    let mut preview: String = c.preview.chars().take(PREVIEW_CHARS).collect();
    if preview.len() < c.preview.len() {
        preview.push('…');
    }
    html! {
        a class={ "dm-row" @if c.unread { " unread" } } href=(href) {
            (render::avatar(Some(&c.peer), profiles.get(&c.peer), ""))
            span class="dm-row-body" {
                span class="dm-row-head" {
                    span class="name" { (name) }
                    span class="time" title=(render::full_time(c.last_at)) { (render::age(c.last_at)) }
                }
                span class="dm-preview" {
                    @if c.last_is_mine { span class="muted" { "You: " } }
                    (preview)
                }
            }
            @if c.unread { span class="dot" { span class="visually-hidden" { ", unread" } } }
        }
    }
}

/// Start a conversation with anyone, by their key.
fn start_form() -> Markup {
    html! {
        form class="dm-start" method="get" action="/messages/to" {
            label for="dm-to" class="visually-hidden" { "Message someone" }
            input id="dm-to" type="text" name="who" placeholder="npub or nprofile" autocomplete="off" required;
            button { "Message" }
        }
    }
}

#[derive(Deserialize)]
pub struct ToQuery {
    who: String,
}

/// GET /messages/to: the conversation with whoever the form named.
pub async fn to(State(app): State<Shared>, Query(q): Query<ToQuery>) -> Response {
    match parse_person(q.who.trim()) {
        Some(pk) => Redirect::to(&format!("/m/{}", render::npub(&pk))).into_response(),
        None => {
            app.flash(Flash::Error(
                "That isn't a key Satori can read. Paste their npub or nprofile.".into(),
            ));
            Redirect::to("/messages").into_response()
        }
    }
}

#[derive(Deserialize, Default)]
pub struct ThreadQuery {
    #[serde(default)]
    list: bool,
}

/// GET /m/{npub}: one conversation, opened as the page loads.
pub async fn thread(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<ThreadQuery>,
    headers: HeaderMap,
) -> Response {
    let Some(peer) = parse_person(&id) else {
        return shell::page(
            &app,
            "Messages",
            Nav::Messages,
            html! { p class="state" { "That isn't a key Satori can read." } },
        );
    };
    let me = app.core.pubkey();
    if q.list && shell::is_fragment_request(&headers) {
        return sync(&app, move |app, outcome| {
            app.core.dm_mark_read(&peer);
            placed(messages(app, &peer, Some(outcome)), "#dm-messages")
        })
        .await;
    }
    app.core.dm_mark_read(&peer);
    let profiles = profiles(&app, [peer].into_iter().chain(me));
    let name = render::name(&peer, &profiles);
    let url = format!("/m/{}", render::npub(&peer));
    let body = html! {
        div class="dm-thread" {
            header class="dm-head" {
                a href="/messages" class="back" { "← Messages" }
                a class="dm-who" href={ "/p/" (render::npub(&peer)) } {
                    (render::avatar(Some(&peer), profiles.get(&peer), "sm"))
                    span class="name" { (name) }
                }
            }
            @if q.list {
                (messages(&app, &peer, None))
            } @else {
                div id="dm-messages" h-get={ (url) "?list=true" } h-trigger="load" h-target="#dm-messages" h-swap="outer" {
                    (messages_body(&app, &peer))
                    p class="state quiet" { "Checking for new messages…" }
                    noscript { p class="state" { a href={ (url) "?list=true" } { "Check for new messages" } } }
                }
            }
            (send_form(&peer, "", None))
        }
    };
    shell::page(&app, &name, Nav::Messages, body)
}

fn messages(app: &App, peer: &PublicKey, outcome: Option<Outcome>) -> Markup {
    let url = format!("/m/{}", render::npub(peer));
    html! {
        div id="dm-messages" {
            (messages_body(app, peer))
            @match outcome {
                Some(Outcome::Failed(why)) => p class="state quiet" { "Some new messages couldn't be opened: " (why) " " a href=(url) { "Try again" } },
                Some(Outcome::Slow) => p class="state quiet" { "New messages are still being opened. " a href=(url) { "Check again" } },
                _ => {},
            }
        }
    }
}

fn messages_body(app: &App, peer: &PublicKey) -> Markup {
    let thread = app.core.dm_thread(peer);
    let me = app.core.pubkey();
    html! {
        @if thread.is_empty() {
            p class="state" { "No messages yet. Say hello below; only the two of you can read what you write." }
        }
        ol class="dm-messages" {
            @for m in &thread { (bubble(m, me)) }
        }
    }
}

fn bubble(m: &Message, me: Option<PublicKey>) -> Markup {
    let mine = Some(m.from) == me;
    let no_profiles = HashMap::new();
    html! {
        li class={ "dm-msg" @if mine { " mine" } @else { " theirs" } } {
            div class="dm-text" { (render::content(&m.text, &no_profiles)) }
            span class="dm-meta" {
                time title=(render::full_time(m.at)) { (render::age(m.at)) }
                @if m.legacy { " · " span title="Sent the old way (NIP-04): who wrote to whom and when is public." { "older format" } }
            }
        }
    }
}

/// The box to write in. `error` says why the last send didn't go, and
/// `text` keeps what was written.
fn send_form(peer: &PublicKey, text: &str, error: Option<&str>) -> Markup {
    let url = format!("/m/{}", render::npub(peer));
    html! {
        form id="dm-send" class="dm-send" method="post" action=(url) h-target="#dm-send" h-swap="outer" {
            @if let Some(e) = error { p class="inline-error" role="alert" { (e) } }
            label for="dm-text" class="visually-hidden" { "Message" }
            textarea id="dm-text" name="text" rows="2" maxlength=(MAX_TEXT) placeholder="Write a message" required { (text) }
            button class="primary" { "Send" }
        }
    }
}

#[derive(Deserialize)]
pub struct SendForm {
    text: String,
}

/// POST /m/{npub}: send a message, then show the conversation with it.
pub async fn send(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(f): Form<SendForm>,
) -> Response {
    let Some(peer) = parse_person(&id) else {
        return Redirect::to("/messages").into_response();
    };
    let text = f.text.trim().to_owned();
    let helm = shell::is_helm_request(&headers);
    if text.is_empty() || text.chars().count() > MAX_TEXT {
        let why = if text.is_empty() {
            "Write something first."
        } else {
            "That's too long for one message."
        };
        return answer(&app, &peer, helm, &f.text, Some(why));
    }
    let rx = app.core.dm_send(peer, text.clone(), None);
    signer::publish(
        &app,
        rx,
        Box::new(move |app, outcome| match outcome {
            Outcome::Failed(why) => answer(app, &peer, helm, &text, Some(&why)),
            Outcome::Slow => answer(
                app,
                &peer,
                helm,
                "",
                Some("It's taking a while; the message will appear here once it's sent."),
            ),
            _ => answer(app, &peer, helm, "", None),
        }),
    )
    .await
}

/// After a send: an empty box and the conversation with the new message,
/// or the box with what you wrote and why it didn't go.
fn answer(app: &App, peer: &PublicKey, helm: bool, text: &str, error: Option<&str>) -> Response {
    if !helm {
        if let Some(e) = error {
            app.flash(Flash::Error(e.to_owned()));
        }
        return Redirect::to(&format!("/m/{}", render::npub(peer))).into_response();
    }
    let m = html! {
        (send_form(peer, text, error))
        @if error.is_none() {
            div id="dm-messages" h-oob="outer" { (messages_body(app, peer)) }
        }
    };
    placed(m, "#dm-send")
}

/// A fragment that says where it goes: a chain's last answer comes back
/// to the request that carried the signer, whose own placement is gone.
fn placed(m: Markup, target: &'static str) -> Response {
    let mut res = shell::fragment(m);
    let h = res.headers_mut();
    h.insert("H-Retarget", HeaderValue::from_static(target));
    h.insert("H-Reswap", HeaderValue::from_static("outer"));
    res
}

/// GET /messages/dot: the unread dot on Messages.
pub async fn dot(State(app): State<Shared>) -> Response {
    shell::fragment(shell::dm_dots(app.core.dm_unread()))
}

/// Names for the people on the page, fetching any the cache lacks.
fn profiles(app: &App, who: impl Iterator<Item = PublicKey>) -> HashMap<PublicKey, Profile> {
    let who: Vec<PublicKey> = who.collect();
    let _ = app.core.ensure_profiles(who.clone());
    who.iter()
        .filter_map(|pk| app.core.profile_of(pk).map(|p| (*pk, p)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_keeps_its_tab() {
        assert_eq!(list_url(Tab::Inbox, false), "/messages");
        assert_eq!(
            list_url(Tab::Requests, true),
            "/messages?tab=requests&list=true"
        );
    }
}
