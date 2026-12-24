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
use axum::http::{HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::manager::{FeedEvent, FeedRx, Live, ParentNote, Profile, SuppressedNotif};
use satori_core::nip::{comment, nip10};
use serde::Deserialize;
use tokio::time::Instant;

use crate::pages::actions::Mine;
use crate::pages::gaps::for_asker;
use crate::pages::post::note_id;
use crate::render;
use crate::shell::{self, Icon, Nav};
use crate::state::{App, Shared};

/// How long to wait for what the relays add to the list.
const RELAY_READ: Duration = Duration::from_secs(8);
/// How long the posts the notifications are about may take to load.
const PARENTS_READ: Duration = Duration::from_secs(3);
/// The same for a list shown at once.
const PARENTS_FIRST: Duration = Duration::from_millis(300);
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
    /// The list is on the page: wait for what the relays add to it.
    #[serde(default)]
    rest: bool,
    /// The date of the last row on the page.
    floor: Option<u64>,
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

/// The page, with the notifications the store has. What the relays add
/// comes after, by itself with JavaScript.
pub async fn page(
    State(app): State<Shared>,
    Query(q): Query<NotifQuery>,
    headers: HeaderMap,
) -> Response {
    if q.list && shell::is_fragment_request(&headers) {
        return if q.rest {
            rest(&app, &q).await
        } else {
            shell::fragment(saved(&app, &q).await)
        };
    }
    // A column's link opened without JavaScript is the page itself.
    let q = NotifQuery { col: false, ..q };
    visit(&app, q.window.is_some());
    let body = if q.list {
        // Asked for without JavaScript: the whole answer at once.
        let got = read(app.core.notifications(), RELAY_READ, true).await;
        let page = draw(&app, &q, got, Stage::Final, &mut Parents::default()).await;
        html! { div id="notifs" { (page.strip) (page.rows) (page.receipts) } }
    } else {
        saved(&app, &q).await
    };
    shell::page(&app, "Notifications", Nav::Notifications, body)
}

/// Opening Notifications marks them seen. What counts as new is what came
/// after the visit before this one; `within`, a chip or a time window, is
/// still the same visit.
fn visit(app: &App, within: bool) {
    let before = satori_core::read_state::load().notif;
    app.core.mark_notifications_seen();
    app.notif_unread.store(false, Ordering::SeqCst);
    if !within || app.notif_seen_before.load(Ordering::SeqCst) == 0 {
        app.notif_seen_before.store(before, Ordering::SeqCst);
    }
}

/// Notifications as a column (desktop's, D68). Opening it counts as a
/// visit, as opening the page does.
pub async fn column(app: &App) -> Markup {
    visit(app, false);
    let q = NotifQuery {
        col: true,
        ..Default::default()
    };
    saved(app, &q).await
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

/// What the core has sent of one answer.
#[derive(Default)]
struct Got {
    /// The last list it sent: the store's, then the relays' added to it.
    list: Option<(Vec<Event>, Vec<Profile>)>,
    failed: bool,
    /// It has said everything.
    done: bool,
    /// The rest of it, while there's more to come.
    rx: Option<FeedRx>,
}

/// Read a notifications answer: its first list, or `all` of it.
async fn read(mut rx: FeedRx, wait: Duration, all: bool) -> Got {
    let mut got = Got::default();
    let stop = Instant::now() + wait;
    while let Ok(ev) = tokio::time::timeout_at(stop, rx.recv()).await {
        match ev {
            Some(FeedEvent::Notifications(list, profiles)) => {
                got.list = Some((list, profiles));
                if !all {
                    break;
                }
            }
            Some(FeedEvent::Failed(_)) => got.failed = true,
            Some(_) => {}
            None => {
                got.done = true;
                return got;
            }
        }
    }
    got.rx = Some(rx);
    got
}

/// What a list shown at once is still waiting for, kept for the page to
/// come back for. One slot: one person uses the server, and a second page
/// just asks again.
pub struct Waiting {
    since: Instant,
    rx: FeedRx,
    parents: Parents,
}
pub type Pending = Option<Waiting>;

/// A page comes back for the rest at once; one that didn't never will.
const PENDING_KEPT: Duration = Duration::from_secs(20);

/// The list as the store has it, and the piece that asks for the rest.
async fn saved(app: &App, q: &NotifQuery) -> Markup {
    let mut got = read(app.core.notifications(), RELAY_READ, false).await;
    let rx = got.rx.take();
    let stage = if got.done { Stage::Final } else { Stage::Saved };
    let mut parents = Parents::default();
    let page = draw(app, q, got, stage, &mut parents).await;
    *app.notif_pending.lock().unwrap() = rx.map(|rx| Waiting {
        since: Instant::now(),
        rx,
        parents,
    });
    html! { div id="notifs" { (page.strip) div id="notifs-rows" { (page.rows) } (page.receipts) } }
}

/// The same list with what the relays added, merged into the page row by
/// row (`morph`), so nothing the reader has in view is redrawn or moves,
/// and an open menu stays open.
async fn rest(app: &App, q: &NotifQuery) -> Response {
    let pending = app.notif_pending.lock().unwrap().take();
    let (rx, mut parents) = match pending {
        Some(w) if w.since.elapsed() < PENDING_KEPT => (w.rx, w.parents),
        _ => (app.core.notifications(), Parents::default()),
    };
    let got = read(rx, RELAY_READ, true).await;
    if got.list.is_none() {
        // The saved ones are on the page already.
        return shell::fragment(html! {
            div id="notifs-rest" { (unfinished(q)) }
        });
    }
    let page = draw(app, q, got, Stage::Final, &mut parents).await;
    merged(&page)
}

/// Not into a list picked since: that one's own answer is on its way.
fn merged(page: &Drawn) -> Response {
    let mut res = for_asker(
        shell::fragment(html! {
            (page.rows)
            (beside(&page.chips))
            (beside(&page.receipts))
        }),
        "closest #notifs-rows",
    );
    res.headers_mut()
        .insert("H-Reswap", HeaderValue::from_static("morph"));
    res
}

/// A piece merged into the one with its id.
fn beside(piece: &Markup) -> Markup {
    let html = &piece.0;
    let name = html.find(' ').unwrap_or(0);
    maud::PreEscaped(format!(
        "{} h-oob=\"morph\"{}",
        &html[..name],
        &html[name..]
    ))
}

/// Under a list the relays may still have more for.
fn unfinished(q: &NotifQuery) -> Markup {
    let (win, _) = window(q);
    let only = q.only.as_deref().and_then(What::from_key);
    let (href, target, swap) = link(&address(win, only), q.col);
    html! {
        p class="state quiet" { "More may still be coming in from relays. " a href=(href) h-target=[target] h-swap=[swap] { "Check again" } }
    }
}

/// Asks for what the relays add to a list from the store. `floor` is the
/// date of its last row: what is shown stays.
fn asking(q: &NotifQuery, floor: Option<u64>) -> Markup {
    let (win, _) = window(q);
    let here = address(win, q.only.as_deref().and_then(What::from_key));
    let mut url = format!("{here}&list=true&rest=true&col={}", q.col);
    if let Some(floor) = floor {
        url.push_str(&format!("&floor={floor}"));
    }
    html! {
        div id="notifs-rest" h-get=(url) h-trigger="load" h-target="this" h-swap="outer" h-push-url="false" {
            @if floor.is_none() {
                div class="needs-js" { (render::skeleton("Loading notifications…")) }
                noscript { p class="state" { "Nothing saved in this time." } }
            }
            p class="state quiet" {
                @if floor.is_some() { span class="needs-js" role="status" { "Checking the relays for more…" } }
                noscript { "The relays may have more. " a href={ (here) "&list=true" } { "Check them" } }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    /// What the store has; the relays are still being asked.
    Saved,
    /// Everything there will be.
    Final,
}

/// The rows a window and its cutoff keep: those since `cutoff`, at most
/// [`SHOWN`], and always down to `floor`, the last row already on the page.
fn keep(notes: &mut Vec<Event>, cutoff: u64, only: Option<What>, floor: Option<u64>) -> Counts {
    let cutoff = floor.map_or(cutoff, |f| cutoff.min(f));
    notes.retain(|ev| ev.created_at.as_secs() >= cutoff);
    let mut counts = [0usize; What::ALL.len()];
    for ev in notes.iter() {
        counts[what(ev) as usize] += 1;
    }
    if let Some(w) = only {
        notes.retain(|ev| what(ev) == w);
    }
    let shown = floor.map_or(0, |f| {
        notes.partition_point(|ev| ev.created_at.as_secs() >= f)
    });
    notes.truncate(shown.max(SHOWN));
    counts
}

type Counts = [usize; What::ALL.len()];

/// The list's parts, which the relays' answer goes into one by one.
struct Drawn {
    strip: Markup,
    chips: Markup,
    rows: Markup,
    receipts: Markup,
}

/// The list: newest first, split into New and Earlier.
async fn draw(app: &App, q: &NotifQuery, got: Got, stage: Stage, parents: &mut Parents) -> Drawn {
    let complete = got.done && !got.failed;
    let Some((mut notes, list_profiles)) = got.list else {
        return Drawn {
            strip: html! {},
            chips: html! {},
            rows: html! {
                p class="state" { "Couldn't load notifications. " a href="/notifications" { "Try again" } }
            },
            receipts: html! {},
        };
    };
    // The window scopes the chips and the rows alike, so a chip's count
    // is the rows its click shows.
    let (win, secs) = window(q);
    let only = q.only.as_deref().and_then(What::from_key);
    let cutoff = Timestamp::now().as_secs().saturating_sub(secs);
    let counts = keep(&mut notes, cutoff, only, q.floor);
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
    let wait = match stage {
        // The rest of the page brings what this doesn't have in time.
        Stage::Saved => PARENTS_FIRST,
        Stage::Final => PARENTS_READ,
    };
    let parents = parents.read(app, parent_ids, wait).await;
    let me = app.core.pubkey();
    let seen_before = app.notif_seen_before.load(Ordering::SeqCst);
    let split = notes
        .iter()
        .position(|ev| ev.created_at.as_secs() <= seen_before)
        .unwrap_or(notes.len());
    let rows = html! {
        @if notes.is_empty() && stage == Stage::Final {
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
        @if stage == Stage::Saved {
            (asking(q, notes.last().map(|ev| ev.created_at.as_secs())))
        } @else if !complete {
            (unfinished(q))
        }
    };
    let chips = chips(win, only, &counts, q.col);
    Drawn {
        strip: strip(win, only, &chips, q.col),
        chips,
        rows,
        receipts: receipts(&suppressed, &profiles),
    }
}

/// The posts the notifications are about, over a page's two answers: the
/// relays are asked for the ones that are gone once, not once for each.
#[derive(Default)]
struct Parents {
    found: HashMap<String, ParentNote>,
    /// The posts the core has been asked for.
    asked: Vec<String>,
    rx: Option<FeedRx>,
}

impl Parents {
    /// What is known of `ids` within `wait`. The core answers only when it
    /// has asked the relays for the ones the store lacks, so until then
    /// the ones shown last stand in.
    async fn read(
        &mut self,
        app: &App,
        ids: Vec<String>,
        wait: Duration,
    ) -> HashMap<String, ParentNote> {
        let stop = Instant::now() + wait;
        self.settle(stop).await;
        let new: Vec<String> = ids
            .iter()
            .filter(|id| !self.asked.contains(id))
            .cloned()
            .collect();
        if self.rx.is_none() && !new.is_empty() {
            self.rx = Some(app.core.load_parents(new.clone()));
            self.asked.extend(new);
            self.settle(stop).await;
        }
        let mut shown = match self.rx {
            Some(_) => app.notif_parents.lock().unwrap().clone(),
            // The core has answered for all of them: one it left out is
            // deleted, or gone.
            None => HashMap::new(),
        };
        shown.extend(self.found.clone());
        shown.retain(|id, _| ids.contains(id));
        *app.notif_parents.lock().unwrap() = shown.clone();
        shown
    }

    /// Take the core's answer, if it comes in time. It sends nothing when
    /// it found none.
    async fn settle(&mut self, stop: Instant) {
        let Some(rx) = &mut self.rx else {
            return;
        };
        if let Ok(answer) = tokio::time::timeout_at(stop, rx.recv()).await {
            if let Some(FeedEvent::Parents(map)) = answer {
                self.found.extend(map);
            }
            self.rx = None;
        }
    }
}

/// The window picker and a chip for each kind of notification in the
/// window, with its count (desktop's tally strip). A chip filters to its
/// kind; the chosen one clears it.
fn strip(win: &str, only: Option<What>, chips: &Markup, col: bool) -> Markup {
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
            (chips)
        }
    }
}

fn chips(win: &str, only: Option<What>, counts: &[usize], col: bool) -> Markup {
    html! {
        div id="notif-chips" {
            @for w in What::ALL {
                @let n = counts[w as usize];
                @if n > 0 || only == Some(w) {
                    @let on = only == Some(w);
                    @let (href, target, swap) = link(&address(win, (!on).then_some(w)), col);
                    a id={ "notif-chip-" (w.key()) } class={ "chip" @if on { " on" } } href=(href) h-target=[target] h-swap=[swap] aria-pressed=(on) {
                        (w.chip()) " " span class="count" { (n) }
                    }
                }
            }
        }
    }
}

/// "200 hidden, see why": what the trust and spam settings held back,
/// each with its reason and a Show anyway for this session. Always on the
/// page, though hidden while empty, for the relays' answer to add to.
fn receipts(suppressed: &[SuppressedNotif], profiles: &HashMap<PublicKey, Profile>) -> Markup {
    html! {
        details id="notif-receipts" class="receipts" {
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
        // An id on every row, so the relays' answer merges into the page.
        article class="post notif" id=(if own_words { crate::pages::actions::post_dom_id(&ev.id) } else { format!("notif-{}", ev.id.to_hex()) }) {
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

    fn at(secs: u64, kind: Kind) -> Event {
        let keys = Keys::generate();
        let unsigned =
            UnsignedEvent::new(keys.public_key(), Timestamp::from(secs), kind, vec![], "hi");
        keys.sign_event(unsigned).unwrap()
    }

    /// The saved list shows at once, whatever the relays do; the rest is
    /// read from the same answer later.
    #[tokio::test(start_paused = true)]
    async fn saved_notifications_dont_wait_for_relays() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let saved = vec![at(10, Kind::TextNote)];
        tx.send(FeedEvent::Notifications(saved.clone(), vec![]))
            .ok();
        let start = Instant::now();
        let mut got = read(rx, RELAY_READ, false).await;
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert!(got.list.is_some() && !got.done);

        let more = vec![at(20, Kind::TextNote), saved[0].clone()];
        tx.send(FeedEvent::Notifications(more, vec![])).ok();
        drop(tx);
        let got = read(got.rx.take().unwrap(), RELAY_READ, true).await;
        assert!(got.done && !got.failed);
        assert_eq!(got.list.unwrap().0.len(), 2);
    }

    #[test]
    fn what_is_on_the_page_stays() {
        let page: Vec<Event> = (0..SHOWN as u64)
            .map(|i| at(1_000 - i, Kind::TextNote))
            .collect();
        let floor = page.last().map(|ev| ev.created_at.as_secs());
        // Ten more arrive, and the window has moved past the last rows.
        let mut notes: Vec<Event> = (0..10).map(|i| at(1_010 - i, Kind::Reaction)).collect();
        notes.extend(page.iter().cloned());
        let mut fresh = notes.clone();
        let counts = keep(&mut notes, 950, None, floor);
        assert_eq!(notes.len(), SHOWN + 10);
        assert_eq!(counts.iter().sum::<usize>(), SHOWN + 10);
        // A new visit shows the window as it is.
        keep(&mut fresh, 950, None, None);
        assert_eq!(fresh.len(), 61);
        // A chip shows its kind, and the counts stay the window's.
        let counts = keep(&mut fresh, 950, Some(What::Reaction), None);
        assert_eq!((fresh.len(), counts[What::Reaction as usize]), (10, 10));
        assert_eq!(counts[What::Mention as usize], 51);
    }

    /// Late answers go to the list that asked, or nowhere, and leave the
    /// open menus around it alone.
    #[test]
    fn the_rest_joins_only_the_list_that_asked() {
        let page = Drawn {
            strip: strip("7d", None, &html! {}, false),
            chips: chips("7d", None, &[1; What::ALL.len()], false),
            rows: html! { p { "row" } },
            receipts: receipts(&[], &HashMap::new()),
        };
        let res = merged(&page);
        assert_eq!(res.headers()["H-Retarget"], "closest #notifs-rows");
        assert_eq!(res.headers()["H-Reswap"], "morph");
        assert_eq!(
            beside(&page.receipts)
                .0
                .find("<details h-oob=\"morph\" id="),
            Some(0)
        );
        assert!(
            beside(&page.chips)
                .0
                .starts_with("<div h-oob=\"morph\" id=")
        );
    }

    #[test]
    fn an_empty_list_doesnt_load_forever_without_javascript() {
        let html = asking(&NotifQuery::default(), None).into_string();
        assert!(html.contains("<noscript><p class=\"state\">Nothing saved in this time."));
        assert!(html.contains("<div class=\"needs-js\"><div class=\"skeleton\""));
    }

    /// A deleted post's words used to stay for as long as the server ran.
    #[tokio::test(start_paused = true)]
    async fn parents_the_core_leaves_out_are_dropped() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut parents = Parents {
            asked: vec!["a".into()],
            rx: Some(rx),
            ..Default::default()
        };
        let soon = || Instant::now() + PARENTS_FIRST;
        parents.settle(soon()).await;
        assert!(parents.rx.is_some(), "still asking");
        // It found nothing, and says so by hanging up.
        drop(tx);
        parents.settle(soon()).await;
        assert!(parents.rx.is_none() && parents.found.is_empty());
    }

    #[test]
    fn the_rest_is_asked_for_as_shown() {
        let q = NotifQuery {
            window: Some("24h".into()),
            only: Some("zaps".into()),
            col: true,
            ..Default::default()
        };
        let html = asking(&q, Some(7)).into_string();
        assert!(
            html.contains("/notifications?window=24h&amp;only=zaps&amp;list=true&amp;rest=true&amp;col=true&amp;floor=7"),
            "{html}"
        );
        assert!(html.contains("<noscript>"), "{html}");
    }
}
