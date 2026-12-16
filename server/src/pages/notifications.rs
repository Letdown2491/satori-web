//! Notifications (#9): replies, mentions, quotes, reposts, zaps and poll
//! votes on your posts, from the core's notification stream, with the
//! reply context design.md names ("On your post", the post's words
//! beneath). Opening the page marks them seen.
//!
//! The unread dot on Notifications comes from the core too: its live
//! subscription says at once when someone mentions you, and a full check
//! every 15 minutes catches what a dropped connection missed, as desktop
//! does (shell.rs watch_notif).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::manager::{FeedEvent, Live, ParentNote, Profile, SuppressedNotif};
use satori_core::nip::{comment, nip10};
use serde::Deserialize;

use crate::pages::actions::Mine;
use crate::pages::post::note_id;
use crate::render;
use crate::shell::{self, Icon, Nav};
use crate::state::{App, Shared};

/// How long the list waits for the relays' answer before showing what
/// the store has.
const RELAY_READ: Duration = Duration::from_secs(8);
/// How long the posts the notifications are about may take to load.
const PARENTS_READ: Duration = Duration::from_secs(3);
/// The safety net under the live subscription.
const RECHECK: Duration = Duration::from_secs(15 * 60);
/// The first check waits for the account's first feed to load.
const FIRST_CHECK: Duration = Duration::from_secs(20);
/// Notifications shown on the page.
const SHOWN: usize = 100;

/// Keep the unread dot: lit by the live subscription, checked in full at
/// start and every 15 minutes. Runs for the server's life.
pub fn watch(app: Arc<App>) {
    let mut live = app.core.subscribe_live();
    tokio::spawn({
        let app = Arc::clone(&app);
        async move {
            loop {
                match live.recv().await {
                    Ok(Live::Mention) => app.notif_unread.store(true, Ordering::SeqCst),
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(_) => break,
                }
            }
        }
    });
    tokio::spawn(async move {
        tokio::time::sleep(FIRST_CHECK).await;
        loop {
            if app.core.pubkey().is_some() {
                check(&app).await;
            }
            tokio::time::sleep(RECHECK).await;
        }
    });
}

/// One full check: the core's verdict on whether anything is newer than
/// what you last saw.
async fn check(app: &App) {
    let mut rx = app.core.notifications();
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(60), rx.recv()).await {
        if let FeedEvent::NotifDot(unread) = ev {
            app.notif_unread.store(unread, Ordering::SeqCst);
            return;
        }
    }
}

#[derive(Deserialize, Default)]
pub struct NotifQuery {
    #[serde(default)]
    list: bool,
    /// The time window: 24h, 7d (the default, as desktop's) or 30d.
    window: Option<String>,
    /// One kind of notification, from its chip.
    only: Option<String>,
    /// Shown in a column: its links change only the column.
    #[serde(default)]
    col: bool,
}

/// Desktop's time windows (views/notifications.rs NotifWindow).
const WINDOWS: [(&str, u64); 3] = [("24h", 86_400), ("7d", 7 * 86_400), ("30d", 30 * 86_400)];

/// The window a query names, or 7 days.
fn window(q: &NotifQuery) -> (&'static str, u64) {
    WINDOWS
        .iter()
        .find(|(l, _)| Some(*l) == q.window.as_deref())
        .copied()
        .unwrap_or(WINDOWS[1])
}

/// The address of the list with this window and chip.
fn address(window: &str, only: Option<What>) -> String {
    match only {
        Some(w) => format!("/notifications?window={window}&only={}", w.key()),
        None => format!("/notifications?window={window}"),
    }
}

/// The page, with the list loading into it: relays take a few seconds.
pub async fn page(
    State(app): State<Shared>,
    Query(q): Query<NotifQuery>,
    headers: HeaderMap,
) -> Response {
    if q.list && shell::is_fragment_request(&headers) {
        return shell::fragment(list(&app, &q).await);
    }
    // A column's link opened without JavaScript is the page itself.
    let q = NotifQuery { col: false, ..q };
    // What counts as new is what came after your last visit.
    let seen_before = satori_core::read_state::load().notif;
    app.core.mark_notifications_seen();
    app.notif_unread.store(false, Ordering::SeqCst);
    app.notif_seen_before.store(seen_before, Ordering::SeqCst);
    let (win, _) = window(&q);
    let only = q.only.as_deref().and_then(What::from_key);
    let here = address(win, only);
    let body = if q.list {
        list(&app, &q).await
    } else {
        html! {
            div id="notifs" h-get={ (here) "&list=true" } h-trigger="load" h-target="#notifs" h-swap="outer" {
                (render::skeleton("Loading notifications…"))
                noscript { p class="state" { a href={ (here) "&list=true" } { "Show notifications" } } }
            }
        }
    };
    shell::page(&app, "Notifications", Nav::Notifications, body)
}

/// Notifications as a column (desktop's, D68): the list loads into it,
/// and opening it counts as a visit, as opening the page does.
pub fn column(app: &App) -> Markup {
    app.notif_seen_before
        .store(satori_core::read_state::load().notif, Ordering::SeqCst);
    app.core.mark_notifications_seen();
    app.notif_unread.store(false, Ordering::SeqCst);
    let here = "/notifications?window=7d&list=true&col=true";
    html! {
        div id="notifs" h-get=(here) h-trigger="load" h-target="#notifs" h-swap="outer" {
            (render::skeleton("Loading notifications…"))
            noscript { p class="state" { a href="/notifications" { "Show notifications" } } }
        }
    }
}

/// A link within the list: to the page, or in a column, to the list
/// alone, swapped into the column.
fn link(href: &str, col: bool) -> (String, Option<&'static str>, Option<&'static str>) {
    if col {
        (
            format!("{href}&list=true&col=true"),
            Some("#notifs"),
            Some("outer"),
        )
    } else {
        (href.to_string(), None, None)
    }
}

/// The list: the core's last word within the wait, newest first, split
/// into New and Earlier.
async fn list(app: &App, q: &NotifQuery) -> Markup {
    let mut rx = app.core.notifications();
    let mut found: Option<(Vec<Event>, Vec<Profile>)> = None;
    let mut failed = false;
    let mut complete = false;
    let stop = tokio::time::sleep(RELAY_READ);
    tokio::pin!(stop);
    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
                Some(FeedEvent::Notifications(list, profiles)) => found = Some((list, profiles)),
                Some(FeedEvent::Failed(_)) => failed = true,
                Some(_) => {}
                None => { complete = true; break; }
            },
            _ = &mut stop => break,
        }
    }
    let Some((mut notes, list_profiles)) = found else {
        return html! {
            div id="notifs" {
                @if failed {
                    p class="state" { "Couldn't load notifications. " a href="/notifications" { "Try again" } }
                } @else {
                    p class="state" { "Nothing yet. Replies, mentions and zaps on your posts show up here." }
                }
            }
        };
    };
    // The window scopes the chips and the rows alike, so a chip's count
    // is the rows its click shows.
    let (win, secs) = window(q);
    let only = q.only.as_deref().and_then(What::from_key);
    let cutoff = Timestamp::now().as_secs().saturating_sub(secs);
    notes.retain(|ev| ev.created_at.as_secs() >= cutoff);
    let mut counts = [0usize; What::ALL.len()];
    for ev in &notes {
        counts[what(ev) as usize] += 1;
    }
    if let Some(w) = only {
        notes.retain(|ev| what(ev) == w);
    }
    notes.truncate(SHOWN);
    let suppressed = app.core.suppressed_notifications();
    let mine = Mine::now(app);
    let mut profiles: HashMap<PublicKey, Profile> =
        list_profiles.into_iter().map(|p| (p.pubkey, p)).collect();
    let mut actors: Vec<PublicKey> = notes.iter().map(actor).collect();
    actors.extend(suppressed.iter().map(|s| actor(&s.event)));
    let missing: Vec<PublicKey> = actors
        .iter()
        .filter(|pk| !profiles.contains_key(pk))
        .copied()
        .collect();
    if !missing.is_empty() {
        for pk in missing {
            if let Some(p) = app.core.profile_of(&pk) {
                profiles.insert(pk, p);
            }
        }
    }
    let parent_ids: Vec<String> = {
        let mut ids: Vec<String> = notes.iter().filter_map(parent_id).collect();
        ids.sort();
        ids.dedup();
        ids
    };
    let parents = parents(app, parent_ids).await;
    let me = app.core.pubkey();
    let seen_before = app.notif_seen_before.load(Ordering::SeqCst);
    let split = notes
        .iter()
        .position(|ev| ev.created_at.as_secs() <= seen_before)
        .unwrap_or(notes.len());
    html! {
        div id="notifs" {
            (strip(win, only, &counts, q.col))
            @if notes.is_empty() {
                p class="state" {
                    @if only.is_some() || secs < WINDOWS[2].1 { "Nothing in this time." }
                    @else { "Nothing yet. Replies, mentions and zaps on your posts show up here." }
                }
            }
            @if split > 0 {
                h2 class="section-label" { "New" }
                @for ev in &notes[..split] { (row(ev, &profiles, &parents, me, &mine)) }
            }
            @if split < notes.len() {
                @if split > 0 { h2 class="section-label" { "Earlier" } }
                @for ev in &notes[split..] { (row(ev, &profiles, &parents, me, &mine)) }
            }
            @if !complete {
                @let (href, target, swap) = link(&address(win, only), q.col);
                p class="state quiet" { "More may still be coming in from relays. " a href=(href) h-target=[target] h-swap=[swap] { "Check again" } }
            }
            (receipts(&suppressed, &profiles))
        }
    }
}

async fn parents(app: &App, ids: Vec<String>) -> HashMap<String, ParentNote> {
    if ids.is_empty() {
        return HashMap::new();
    }
    let mut rx = app.core.load_parents(ids);
    match tokio::time::timeout(PARENTS_READ, rx.recv()).await {
        Ok(Some(FeedEvent::Parents(map))) => map,
        _ => HashMap::new(),
    }
}

/// The window picker and a chip for each kind of notification in the
/// window, with its count (desktop's tally strip). A chip filters to its
/// kind; the chosen one clears it.
fn strip(win: &str, only: Option<What>, counts: &[usize], col: bool) -> Markup {
    html! {
        nav class="notif-strip" aria-label="Filter notifications" {
            details class="notif-window" h-dismiss {
                summary aria-label={ "Time: " (win) } {
                    svg class="icon" viewBox="0 0 24 24" aria-hidden="true" { path d="M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM12 7v5l3 2" {} }
                    (win) " ▾"
                }
                div class="menu" role="menu" {
                    @for (label, _) in WINDOWS {
                        @let (href, target, swap) = link(&address(label, only), col);
                        a role="menuitem" href=(href) h-target=[target] h-swap=[swap] aria-current=[(label == win).then_some("true")] { (label) }
                    }
                }
            }
            @for w in What::ALL {
                @let n = counts[w as usize];
                @if n > 0 || only == Some(w) {
                    @let on = only == Some(w);
                    @let (href, target, swap) = link(&address(win, (!on).then_some(w)), col);
                    a class={ "chip" @if on { " on" } } href=(href) h-target=[target] h-swap=[swap] aria-pressed=(on) {
                        (w.chip()) " " span class="count" { (n) }
                    }
                }
            }
        }
    }
}

/// "200 hidden, see why": what the trust and spam settings held back,
/// each with its reason and a Show anyway for this session.
fn receipts(suppressed: &[SuppressedNotif], profiles: &HashMap<PublicKey, Profile>) -> Markup {
    if suppressed.is_empty() {
        return html! {};
    }
    html! {
        details class="receipts" {
            summary { (suppressed.len()) " hidden, see why" }
            ul {
                @for s in suppressed {
                    li {
                        a class="name" href={ "/p/" (render::npub(&actor(&s.event))) } { (render::name(&actor(&s.event), profiles)) }
                        span class="verb" { (verb(&s.event, None)) }
                        span class="reason" { (s.reason) }
                        form method="post" action={ "/notifications/show/" (s.event.pubkey.to_hex()) } {
                            button type="submit" { "Show anyway" }
                        }
                    }
                }
            }
        }
    }
}

/// POST /notifications/show/{hex}: show this author's notifications for
/// the rest of the session.
pub async fn show_anyway(State(app): State<Shared>, Path(hex): Path<String>) -> Response {
    if PublicKey::from_hex(&hex).is_ok() {
        app.core.show_suppressed_author(&hex);
    }
    shell::whole_page(
        Redirect::to("/notifications").into_response(),
        "/notifications",
    )
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum What {
    Reply,
    Mention,
    Reaction,
    Repost,
    Quote,
    PollVote,
    Zap,
}

impl What {
    /// The chips' order, desktop's.
    const ALL: [What; 7] = [
        What::Reply,
        What::Mention,
        What::Reaction,
        What::Repost,
        What::Quote,
        What::PollVote,
        What::Zap,
    ];

    fn chip(self) -> &'static str {
        match self {
            What::Reply => "Replies",
            What::Mention => "Mentions",
            What::Reaction => "Reactions",
            What::Repost => "Reposts",
            What::Quote => "Quotes",
            What::PollVote => "Polls",
            What::Zap => "Zaps",
        }
    }

    fn key(self) -> &'static str {
        match self {
            What::Reply => "replies",
            What::Mention => "mentions",
            What::Reaction => "reactions",
            What::Repost => "reposts",
            What::Quote => "quotes",
            What::PollVote => "polls",
            What::Zap => "zaps",
        }
    }

    fn from_key(k: &str) -> Option<What> {
        What::ALL.into_iter().find(|w| w.key() == k)
    }
}

/// Desktop's classes (notifications.rs notif_type): kind 1 is a reply
/// when it carries an `e` tag, a quote when it carries only `q`.
fn what(ev: &Event) -> What {
    match u16::from(ev.kind) {
        9735 => What::Zap,
        7 => What::Reaction,
        6 | 16 => What::Repost,
        1018 => What::PollVote,
        1111 => What::Reply,
        _ => {
            let has = |name: &str| {
                ev.tags
                    .iter()
                    .any(|t| t.as_slice().first().map(String::as_str) == Some(name))
            };
            if has("e") {
                What::Reply
            } else if has("q") {
                What::Quote
            } else {
                What::Mention
            }
        }
    }
}

/// Who did it: a zap's sender is inside its receipt (core's rule, which
/// muting and the page's profiles use too).
fn actor(ev: &Event) -> PublicKey {
    satori_core::notifications::actor(ev)
}

/// The post a notification is about (desktop's notif_parent_id).
fn parent_id(ev: &Event) -> Option<String> {
    let tag = |name: &str, last: bool| {
        let mut it = ev
            .tags
            .iter()
            .filter(|t| t.as_slice().first().map(String::as_str) == Some(name));
        let t = if last { it.next_back() } else { it.next() };
        t.and_then(|t| t.as_slice().get(1).cloned())
    };
    match u16::from(ev.kind) {
        1 => nip10::reply_parent(ev)
            .map(|(id, _)| id)
            .or_else(|| tag("q", false)),
        1111 => match comment::parse_refs(ev).parent {
            Some(comment::Ref::Event(id)) => Some(id.to_string()),
            _ => None,
        },
        9735 | 1018 | 16 | 6 => tag("e", false),
        7 => tag("e", true),
        _ => None,
    }
}

/// What they did, in words: "replied", "reacted", "zapped 21 sats".
fn verb(ev: &Event, zap: Option<&satori_core::notifications::ZapInfo>) -> String {
    match what(ev) {
        What::Reply => "replied".to_string(),
        What::Mention => "mentioned you".to_string(),
        What::Quote => "quoted your post".to_string(),
        What::Repost => "reposted".to_string(),
        What::PollVote => "voted in your poll".to_string(),
        What::Reaction => match ev.content.trim() {
            "" | "+" => "liked".to_string(),
            _ => "reacted".to_string(),
        },
        What::Zap => match zap.map(|z| z.sats).unwrap_or(0) {
            0 => "zapped".to_string(),
            n => format!("zapped {n} sats"),
        },
    }
}

/// The glyph a row starts with: a speech bubble for a reply, the
/// reaction's own emoji, a bolt for a zap (desktop's kind column).
fn glyph(ev: &Event) -> Markup {
    let icon = |i| html! { (shell::icon(i)) };
    let inner = match what(ev) {
        What::Reply | What::PollVote => icon(Icon::Reply),
        What::Mention => html! { span class="at" { "@" } },
        What::Repost | What::Quote => icon(Icon::Repost),
        What::Zap => icon(Icon::Zap),
        What::Reaction => {
            let c = ev.content.trim();
            let shortcode = c.strip_prefix(':').and_then(|c| c.strip_suffix(':'));
            let url = shortcode.and_then(|code| {
                ev.tags.iter().find_map(|t| {
                    let t = t.as_slice();
                    (t.first().map(String::as_str) == Some("emoji")
                        && t.get(1).map(String::as_str) == Some(code))
                    .then(|| t.get(2).cloned())
                    .flatten()
                })
            });
            match (url, c) {
                (Some(u), _) => {
                    html! { img class="emoji" src=(render::img_url(&u, true)) alt=(c); }
                }
                (None, "" | "+") => icon(Icon::Heart),
                (None, c) => html! { span class="emoji-text" { (c) } },
            }
        }
    };
    html! { span class="notif-glyph" aria-hidden="true" { (inner) } }
}

fn row(
    ev: &Event,
    profiles: &HashMap<PublicKey, Profile>,
    parents: &HashMap<String, ParentNote>,
    me: Option<PublicKey>,
    mine: &Mine,
) -> Markup {
    let who = actor(ev);
    let kind = what(ev);
    let zap = (kind == What::Zap).then(|| satori_core::notifications::parse_zap_receipt(ev));
    let verb = verb(ev, zap.as_ref());
    // A reaction's emoji is the glyph, which is hidden from screen
    // readers; they hear it after the verb.
    let heard = (kind == What::Reaction && !matches!(ev.content.trim(), "" | "+"))
        .then(|| format!(" {}", ev.content.trim()));
    // Where the row leads: the note itself when it has words of its own,
    // else the post it's about.
    let own_words = matches!(kind, What::Reply | What::Mention | What::Quote);
    let parent = parent_id(ev);
    let link = if own_words {
        Some(format!("/e/{}", note_id(&ev.id)))
    } else {
        parent
            .as_deref()
            .and_then(|p| EventId::parse(p).ok())
            .map(|id| format!("/e/{}", note_id(&id)))
    };
    let about = parent.as_ref().and_then(|p| parents.get(p).map(|n| (p, n)));
    html! {
        article class="post notif" id=[own_words.then(|| crate::pages::actions::post_dom_id(&ev.id))] {
            div class="body" {
                header {
                    (glyph(ev))
                    a class="who" href={ "/p/" (render::npub(&who)) } aria-hidden="true" tabindex="-1" {
                        (render::avatar(Some(&who), profiles.get(&who), "inline"))
                    }
                    a class="name" href={ "/p/" (render::npub(&who)) } { (render::name(&who, profiles)) }
                    span class="verb" { (verb) @if let Some(h) = &heard { span class="visually-hidden" { (h) } } }
                    @match &link {
                        Some(l) => a class="time" href=(l) title=(render::full_time(ev.created_at)) { (render::age(ev.created_at)) },
                        None => span class="time" { (render::age(ev.created_at)) },
                    }
                }
                @if let Some((pid, note)) = about {
                    @let label = if Some(note.author) == me { "On your post".to_string() } else { format!("On {}'s post", render::name(&note.author, profiles)) };
                    @let href = EventId::parse(pid).map(|id| format!("/e/{}", note_id(&id))).unwrap_or_default();
                    a class="notif-about" href=(href) {
                        span class="context" { (label) }
                        @if !note.snippet.is_empty() { span class="snippet" { (note.snippet) } }
                    }
                }
                @if own_words {
                    div class="content" { (render::content(&ev.content, profiles)) }
                    (crate::pages::actions::bar(ev, mine))
                }
                @if let Some(z) = &zap && !z.message.trim().is_empty() {
                    div class="content" { (z.message.trim()) }
                }
            }
        }
    }
}

/// The dot beside Notifications, polled by the page so it lights without
/// a reload.
pub async fn dot(State(app): State<Shared>) -> Response {
    // Messages' dot rides the same poll.
    shell::fragment(maud::html! {
        (shell::notif_dots(app.notif_unread.load(Ordering::SeqCst)))
        (shell::dm_dots(app.core.dm_unread()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(tags: Vec<Tag>, kind: Kind) -> Event {
        let keys = Keys::generate();
        let unsigned = UnsignedEvent::new(keys.public_key(), Timestamp::now(), kind, tags, "hi");
        keys.sign_event(unsigned).unwrap()
    }

    #[test]
    fn notes_are_sorted_into_what_they_did() {
        let id = EventId::from_byte_array([1; 32]);
        assert_eq!(
            what(&note(vec![Tag::event(id)], Kind::TextNote)),
            What::Reply
        );
        assert_eq!(
            what(&note(vec![Tag::custom("q", [id.to_hex()])], Kind::TextNote)),
            What::Quote
        );
        assert_eq!(what(&note(vec![], Kind::TextNote)), What::Mention);
        assert_eq!(what(&note(vec![], Kind::Reaction)), What::Reaction);
        assert_eq!(what(&note(vec![], Kind::Custom(9735))), What::Zap);
    }

    #[test]
    fn a_reaction_is_about_its_last_e_tag() {
        let root = EventId::from_byte_array([1; 32]);
        let reacted = EventId::from_byte_array([2; 32]);
        let ev = note(vec![Tag::event(root), Tag::event(reacted)], Kind::Reaction);
        assert_eq!(parent_id(&ev), Some(reacted.to_hex()));
    }
}
