//! The buttons under a post (design.md, Buttons under posts; #8): reply,
//! react, zap, repost, add to list, and Delete in the ⋮ menu of your own
//! posts. Each is a plain form. With JavaScript, helm.js flips the button
//! at once (`h-optimistic`) and the server answers with the bar redrawn
//! from the core's state, which settles it: a failure puts it back and the
//! toast says why. Without JavaScript the form lands on the post's page.
//!
//! The reaction and list menus load when they open, so a feed of forty
//! posts doesn't carry forty copies of them.

use crate::render::sentence;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use crate::form::Form;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::manager::BookmarkSet;
use serde::Deserialize;

use crate::pages::compose::{self, At, Status};
use crate::pages::post::{self, note_id};
use crate::shell::{self, Icon, Nav, icon};
use crate::signer::{self, Outcome};
use crate::state::{App, Flash, Held, Shared};

/// The reactions, in desktop's order (its actions.rs REACTIONS, Android's
/// set since D151).
pub const REACTIONS: &[(&str, &str)] = &[
    ("🧡", "orange heart"),
    ("👍", "thumbs up"),
    ("👎", "thumbs down"),
    ("🤙", "call me"),
    ("🚀", "rocket"),
    ("🤗", "hug"),
    ("😂", "laughing"),
    ("😢", "crying"),
    ("👨‍💻", "technologist"),
    ("👀", "eyes"),
    ("✅", "check mark"),
    ("🤡", "clown"),
    ("🐸", "frog"),
    ("💀", "skull"),
    ("⚡", "lightning"),
    ("🙏", "folded hands"),
    ("🍆", "eggplant"),
];

/// How long a list menu waits for the account's lists from the store.
const LISTS_READ: Duration = Duration::from_secs(2);

/// What you have done to posts, read once per page.
pub struct Mine {
    me: Option<PublicKey>,
    reactions: HashMap<EventId, Vec<String>>,
    reposted: HashSet<EventId>,
    bookmarked: HashSet<EventId>,
    zapped: HashSet<EventId>,
    pub wallet: bool,
    /// What a tap on the bolt sends, or None when the tap opens the zap
    /// sheet (Settings, instant zap).
    instant: Option<u64>,
}

impl Mine {
    pub fn now(app: &App) -> Self {
        let core = &app.core;
        let mut reposted = core.reposted_set();
        reposted.extend(app.held_reposts.lock().unwrap().keys().copied());
        Self {
            me: core.pubkey(),
            reactions: core.my_reactions(),
            reposted,
            bookmarked: core.bookmarked_set(),
            zapped: core.zapped_set(),
            wallet: matches!(
                core.wallet().status(),
                satori_core::wallet::Status::Ready(_)
            ),
            instant: {
                let p = crate::pages::settings::prefs();
                p.zap_instant.then(|| p.instant_sats())
            },
        }
    }

    /// Nothing done to anything, for tests.
    #[cfg(test)]
    pub fn empty() -> Self {
        Self {
            me: None,
            reactions: HashMap::new(),
            reposted: HashSet::new(),
            bookmarked: HashSet::new(),
            zapped: HashSet::new(),
            wallet: false,
            instant: Some(21),
        }
    }

    pub fn wrote(&self, ev: &Event) -> bool {
        self.me == Some(ev.pubkey)
    }
}

/// A like as Android draws it: the heart, not an emoji.
fn is_heart(content: &str) -> bool {
    matches!(content, "+" | "❤" | "❤️")
}

pub(crate) fn key(id: &EventId) -> String {
    id.to_hex()[..KEY].to_string()
}

const KEY: usize = 16;

/// Whether text from an address is a post's key.
pub(crate) fn is_key(text: &str) -> bool {
    text.len() == KEY && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The row of buttons under a post.
pub fn bar(ev: &Event, mine: &Mine) -> Markup {
    let k = key(&ev.id);
    let note = note_id(&ev.id);
    let base = format!("/e/{note}");
    let target = format!("#act-{k}");
    let shown = mine.reactions.get(&ev.id).and_then(|v| v.last());
    let reposted = mine.reposted.contains(&ev.id);
    let listed = mine.bookmarked.contains(&ev.id);
    let zapped = mine.zapped.contains(&ev.id);
    let react_label = match shown {
        Some(c) if is_heart(c) => "Liked".to_string(),
        Some(c) => format!("Reacted with {c}"),
        None => "React".to_string(),
    };
    html! {
        div class="actions" id={ "act-" (k) } {
            // A note takes replies; anything else takes comments, on its
            // own page (NIP-22).
            @if crate::cards::takes_comments(ev) {
                a href={ "/e/" (note) "#comment" } aria-label="Comment" title="Comment" { (icon(Icon::Reply)) }
            } @else {
                a href={ "/new?reply=" (note) } aria-label="Reply" title="Reply" { (icon(Icon::Reply)) }
            }
            // The reply count, the only count the row shows (design.md,
            // Buttons under posts). The page fills it in after it loads.
            span class="count" id={ "rc-" (k) } {}

            details class="act-menu" h-dismiss {
                summary id={ "rs-" (k) } class=[shown.map(|_| "on")] aria-label=(react_label) title="React" {
                    @match shown {
                        Some(c) if !is_heart(c) => span class="glyph" aria-hidden="true" { (c) },
                        _ => (icon(Icon::Heart)),
                    }
                }
                div class="menu reactions" role="menu" id={ "react-" (k) }
                    h-get={ (base) "/react" } h-trigger="intersect once" h-target={ "#react-" (k) } h-swap="outer" {
                    a href={ (base) "/react" } { "Choose a reaction" }
                }
            }

            // Desktop's bolt: a tap zaps the instant amount, or with
            // instant zap off opens the sheet; the post menu's "Zap an
            // amount" opens it either way.
            @if let (true, Some(sats)) = (mine.wallet, mine.instant) {
                form method="post" action={ (base) "/zap" } h-target=(target) h-swap="outer"
                    h-optimistic="class:on" h-optimistic-target={ "#zap-" (k) } {
                    button id={ "zap-" (k) } class=[zapped.then_some("on")]
                        aria-label={ @if zapped { "Zapped. Zap " (sats) " more sats" } @else { "Zap " (sats) " sats" } }
                        title={ "Zap " (sats) " sats" } { (icon(Icon::Zap)) }
                }
            } @else if mine.instant.is_none() {
                a id={ "zap-" (k) } href={ (base) "/zap" } class=[zapped.then_some("on")]
                    aria-label=(if zapped { "Zapped. Zap again" } else { "Zap" }) title="Zap" { (icon(Icon::Zap)) }
            } @else {
                a href="/wallet" class="off" aria-label="Zap (connect a wallet first)" title="Connect a wallet to zap" {
                    (icon(Icon::Zap))
                }
            }

            details class="act-menu" h-dismiss {
                summary id={ "rp-" (k) } class=[reposted.then_some("on")]
                    aria-label=(if reposted { "Reposted" } else { "Repost" }) title="Repost" {
                    (icon(Icon::Repost))
                }
                div class="menu" role="menu" {
                    form method="post" action={ (base) "/repost" } h-target=(target) h-swap="outer"
                        h-optimistic="class:on" h-optimistic-target={ "#rp-" (k) } {
                        button role="menuitem" { @if reposted { "Undo repost" } @else { "Repost" } }
                    }
                    a role="menuitem" href={ "/new?quote=" (note) } { "Quote" }
                }
            }

            details class="act-menu" h-dismiss {
                summary id={ "ls-" (k) } class=[listed.then_some("on")] aria-label=(if listed { "In a list" } else { "Add to list" }) title="Add to list" {
                    (icon(Icon::Bookmark))
                }
                div class="menu" role="menu" id={ "lists-" (k) }
                    h-get={ (base) "/lists" } h-trigger="intersect once" h-target={ "#lists-" (k) } h-swap="outer" {
                    a href={ (base) "/lists" } { "Choose a list" }
                }
            }

            (crate::pages::post_menu::chevron(ev))
        }
    }
}

/// The element id a post's card carries, for Delete to replace.
pub fn post_dom_id(id: &EventId) -> String {
    format!("post-{}", key(id))
}

// --- menus ---------------------------------------------------------------

fn reactions_menu(ev: &Event, mine: &Mine) -> Markup {
    let k = key(&ev.id);
    let base = format!("/e/{}", note_id(&ev.id));
    let sent = mine.reactions.get(&ev.id);
    html! {
        div class="menu reactions" role="menu" id={ "react-" (k) } {
            @for (i, (glyph, name)) in REACTIONS.iter().enumerate() {
                @let on = sent.is_some_and(|v| v.iter().any(|c| c == glyph));
                // The choice shows on the bar's button at once when it
                // changes that button: a first reaction, or taking back the
                // only one. The menu closes as it's chosen (helm.js).
                @let flips_bar = sent.is_none_or(|v| v.is_empty() || (on && v.len() == 1));
                form method="post" action={ (base) "/react" } h-target={ "#act-" (k) } h-swap="outer"
                    h-optimistic="class:on" h-optimistic-target=(if flips_bar { format!("#rs-{k}") } else { format!("#rx-{k}-{i}") }) {
                    input type="hidden" name="content" value=(glyph);
                    button id={ "rx-" (k) "-" (i) } role="menuitemcheckbox" aria-checked=(on) class=[on.then_some("on")]
                        aria-label=(if on { format!("Take back {name}") } else { name.to_string() }) title=(name) {
                        (glyph)
                    }
                }
            }
        }
    }
}

fn lists_menu(ev: &Event, mine: &Mine, sets: &[BookmarkSet]) -> Markup {
    let k = key(&ev.id);
    let base = format!("/e/{}", note_id(&ev.id));
    let entry = |i: usize, d: &str, name: &str, on: bool| {
        html! {
            form method="post" action={ (base) "/list" } h-target={ "#act-" (k) } h-swap="outer"
                // Bookmarks is what the bar's button shows; a set only marks its row.
                h-optimistic="class:on" h-optimistic-target=(if i == 0 { format!("#ls-{k}") } else { format!("#ls-{k}-{i}") }) {
                input type="hidden" name="d" value=(d);
                button id={ "ls-" (k) "-" (i) } role="menuitemcheckbox" aria-checked=(on) class=[on.then_some("on")] {
                    span class="check" aria-hidden="true" { @if on { "✓" } }
                    (name)
                }
            }
        }
    };
    html! {
        div class="menu lists" role="menu" id={ "lists-" (k) } {
            (entry(0, "", "Bookmarks", mine.bookmarked.contains(&ev.id)))
            @for (i, set) in sets.iter().enumerate() {
                (entry(i + 1, &set.d, &set.name, set.notes.contains(&ev.id)))
            }
        }
    }
}

/// The account's bookmark sets, as the store has them.
async fn sets(app: &App) -> Vec<BookmarkSet> {
    let mut rx = app.core.bookmark_sets();
    tokio::time::timeout(LISTS_READ, rx.recv())
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// A menu, as a piece for helm.js or a page without JavaScript.
pub(crate) fn menu_answer(
    app: &App,
    headers: &HeaderMap,
    title: &str,
    ev: &Event,
    menu: Markup,
) -> Response {
    if shell::is_fragment_request(headers) {
        return shell::fragment(menu);
    }
    let profiles = HashMap::new();
    let body = html! {
        div class="compose-context" { (post::card(ev, &profiles, post::Place::Thread, None)) }
        div class="menu-page" { (menu) }
    };
    shell::page(app, title, Nav::None, body)
}

pub(crate) async fn find(app: &App, id: &str) -> Option<Event> {
    compose::find(app, Some(id)).await
}

pub(crate) fn gone() -> Response {
    (
        axum::http::StatusCode::NOT_FOUND,
        "Couldn't find that post.",
    )
        .into_response()
}

pub async fn react_menu(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(ev) = find(&app, &id).await else {
        return gone();
    };
    let menu = reactions_menu(&ev, &Mine::now(&app));
    menu_answer(&app, &headers, "React", &ev, menu)
}

pub async fn lists_page(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(ev) = find(&app, &id).await else {
        return gone();
    };
    let sets = sets(&app).await;
    let menu = lists_menu(&ev, &Mine::now(&app), &sets);
    menu_answer(&app, &headers, "Add to list", &ev, menu)
}

// --- actions -------------------------------------------------------------

/// The answer to an action: the bar redrawn, with the toast saying
/// anything more, or, without JavaScript, the post's page with a notice.
fn settle(app: &App, helm: bool, ev: &Event, toast: Option<Status>) -> Response {
    if !helm {
        if let Some(s) = &toast {
            let text = match s {
                Status::Failed(e) => {
                    Flash::Error(format!("That didn't go through. {}", sentence(e)))
                }
                Status::Problem(e) => Flash::Error(e.clone()),
                Status::Held(..) => Flash::Ok("Reposting. It goes out in a few seconds.".into()),
                Status::Undone => Flash::Ok("Undone. Nothing was sent.".into()),
                _ => Flash::Ok("Done.".into()),
            };
            app.flash(text);
        }
        let url = format!("/e/{}", note_id(&ev.id));
        return Redirect::to(&url).into_response();
    }
    let mine = Mine::now(app);
    shell::fragment(html! {
        (bar(ev, &mine))
        @if let Some(s) = &toast { (oob(compose::status_at(s, At::Toast))) }
    })
}

/// A piece sent beside the answer, which replaces the one on the page with
/// its id (a toast, the new posts pill). It starts with its own `<div`.
pub fn oob(piece: Markup) -> Markup {
    let html = piece.into_string();
    maud::PreEscaped(html.replacen("<div ", "<div h-oob=\"outer\" ", 1))
}

pub(crate) fn outcome_toast(outcome: Outcome) -> Option<Status> {
    match outcome {
        Outcome::Done | Outcome::Undone => None,
        Outcome::Failed(e) => Some(Status::Problem(format!(
            "That didn't go through. {}",
            sentence(&e)
        ))),
        Outcome::Slow => Some(Status::Problem(
            "Still waiting on the signer or relays. It finishes in the background.".into(),
        )),
        Outcome::Held { .. } | Outcome::Scheduled { .. } | Outcome::Uploaded { .. } => None,
    }
}

#[derive(Deserialize)]
pub struct ReactForm {
    content: String,
}

/// React with an emoji, or take it back if you already sent that one.
pub async fn react(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(f): Form<ReactForm>,
) -> Response {
    let helm = shell::is_helm_request(&headers);
    let Some(ev) = find(&app, &id).await else {
        return gone();
    };
    let content = f.content.trim().to_string();
    if !REACTIONS.iter().any(|(g, _)| *g == content) && !is_heart(&content) {
        return settle(
            &app,
            helm,
            &ev,
            Some(Status::Problem("That isn't one of the reactions.".into())),
        );
    }
    let taking_back = app
        .core
        .my_reactions()
        .get(&ev.id)
        .is_some_and(|v| v.contains(&content));
    let rx = if taking_back {
        app.core.unreact(ev.id, &content)
    } else {
        app.core.react(&ev, &content)
    };
    let render: signer::Render =
        Box::new(move |app, outcome| settle(app, helm, &ev, outcome_toast(outcome)));
    signer::publish(&app, rx, render).await
}

/// Repost, or take a repost back: during its undo window that cancels it,
/// afterwards it asks relays to delete it.
pub async fn repost(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let helm = shell::is_helm_request(&headers);
    let Some(ev) = find(&app, &id).await else {
        return gone();
    };
    let held = app.held_reposts.lock().unwrap().remove(&ev.id);
    if let Some(token) = held {
        app.held.lock().unwrap().remove(&token);
        app.core.undo(token);
        return settle(&app, helm, &ev, Some(Status::Undone));
    }
    if app.core.reposted_set().contains(&ev.id) {
        let rx = app.core.unrepost(ev.id);
        let render: signer::Render =
            Box::new(move |app, outcome| settle(app, helm, &ev, outcome_toast(outcome)));
        return signer::publish(&app, rx, render).await;
    }
    let rx = app.core.repost(&ev);
    let render: signer::Render = Box::new(move |app, outcome| match outcome {
        Outcome::Held {
            token,
            hold_secs,
            rx,
        } => {
            let sends_at = std::time::Instant::now() + Duration::from_secs(hold_secs);
            app.held
                .lock()
                .unwrap()
                .insert(token, Held { rx, sends_at });
            app.held_reposts.lock().unwrap().insert(ev.id, token);
            settle(app, helm, &ev, Some(Status::Held(token, hold_secs)))
        }
        other => settle(app, helm, &ev, outcome_toast(other)),
    });
    signer::publish(&app, rx, render).await
}

#[derive(Deserialize, Default)]
pub struct ZapForm {
    /// The amount; none is a tap on the bolt, the instant amount.
    #[serde(default)]
    sats: Option<String>,
    #[serde(default)]
    message: String,
    /// "1": sign the request with a throwaway key.
    #[serde(default)]
    anon: Option<String>,
    /// "sheet" when it came from the zap sheet.
    #[serde(default)]
    from: String,
}

/// POST /e/{id}/zap: a tap on the bolt, or the zap sheet's Zap.
pub async fn zap(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(f): Form<ZapForm>,
) -> Response {
    let helm = shell::is_helm_request(&headers);
    let Some(ev) = find(&app, &id).await else {
        return gone();
    };
    let sheet = f.from == "sheet";
    let sats = match f.sats.as_deref().map(str::trim) {
        None | Some("") if !sheet => Some(crate::pages::settings::prefs().instant_sats()),
        Some(n) => crate::pages::zap::amount(n),
        None => None,
    };
    let message = f.message.trim().to_string();
    let problem = if !Mine::now(&app).wallet {
        Some("Connect a wallet to zap.".to_string())
    } else if sats.is_none() {
        Some("How many sats? A whole number, up to 100,000,000.".to_string())
    } else if message.chars().count() > satori_core::wallet::MESSAGE_CAP {
        Some(format!(
            "A message can be up to {} characters.",
            satori_core::wallet::MESSAGE_CAP
        ))
    } else {
        None
    };
    if let Some(problem) = problem {
        if sheet {
            return crate::pages::zap::again(
                &app,
                &ev,
                f.sats.as_deref(),
                &f.message,
                f.anon.is_some(),
                &problem,
            )
            .await;
        }
        return settle(&app, helm, &ev, Some(Status::Problem(problem)));
    }
    let privacy = if f.anon.is_some() {
        satori_core::wallet::ZapPrivacy::Anonymous
    } else {
        satori_core::wallet::ZapPrivacy::Attributed
    };
    let rx = app
        .core
        .zap(ev.clone(), sats.unwrap_or(0) * 1000, message, privacy);
    let render: signer::Render = Box::new(move |app, outcome| {
        let outcome = match outcome {
            Outcome::Failed(reason) => Outcome::Failed(zap_reason(&reason)),
            other => other,
        };
        if sheet {
            return crate::pages::zap::done(app, &ev, outcome);
        }
        settle(app, helm, &ev, outcome_toast(outcome))
    });
    signer::zap(&app, rx, render).await
}

/// A zap failure in plain words. The core's reasons are short notes for
/// logs ("no lightning address for <hex>").
fn zap_reason(reason: &str) -> String {
    if reason.starts_with("no lightning address") {
        return "They haven't set up a lightning address, so they can't take zaps yet.".into();
    }
    if reason.contains("already in flight") {
        return "A zap on this post is already on its way.".into();
    }
    sentence(reason)
}

#[derive(Deserialize)]
pub struct ListForm {
    #[serde(default)]
    d: String,
}

/// Put the post in a list or take it out: Bookmarks (private, as desktop
/// writes by default) or one of your bookmark sets.
pub async fn list(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(f): Form<ListForm>,
) -> Response {
    let helm = shell::is_helm_request(&headers);
    let Some(ev) = find(&app, &id).await else {
        return gone();
    };
    let rx = if f.d.is_empty() {
        if app.core.is_bookmarked(&ev.id) {
            app.core.unbookmark(ev.id)
        } else {
            app.core.bookmark(&ev, false)
        }
    } else {
        let Some(set) = sets(&app).await.into_iter().find(|s| s.d == f.d) else {
            return settle(
                &app,
                helm,
                &ev,
                Some(Status::Problem("Couldn't find that list.".into())),
            );
        };
        let add = !set.notes.contains(&ev.id);
        app.core.set_in_bookmark_set(set.d, &ev, add)
    };
    let render: signer::Render =
        Box::new(move |app, outcome| settle(app, helm, &ev, outcome_toast(outcome)));
    signer::publish(&app, rx, render).await
}

/// Delete one of your own posts (NIP-09).
pub async fn delete(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let helm = shell::is_helm_request(&headers);
    let Some(ev) = find(&app, &id).await else {
        return gone();
    };
    if !Mine::now(&app).wrote(&ev) {
        return (
            axum::http::StatusCode::FORBIDDEN,
            "You can only delete your own posts.",
        )
            .into_response();
    }
    let rx = app.core.delete(&ev);
    let render: signer::Render = Box::new(move |app, outcome| {
        let dom_id = post_dom_id(&ev.id);
        match outcome {
            Outcome::Done => {
                if helm {
                    shell::fragment(
                        html! { p id=(dom_id) class="state quiet deleted" { "Deleted." } },
                    )
                } else {
                    app.flash(Flash::Ok("Deleted.".into()));
                    Redirect::to("/").into_response()
                }
            }
            other => {
                let toast =
                    outcome_toast(other).unwrap_or(Status::Problem("Couldn't delete it.".into()));
                if helm {
                    // The post stays; the toast says why.
                    let mine = Mine::now(app);
                    let profiles = HashMap::new();
                    shell::fragment(html! {
                        (post::card(&ev, &profiles, post::Place::Thread, Some(&mine)))
                        (oob(compose::status_at(&toast, At::Toast)))
                    })
                } else {
                    settle(app, false, &ev, Some(toast))
                }
            }
        }
    });
    signer::publish(&app, rx, render).await
}
