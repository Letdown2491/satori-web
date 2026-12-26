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
use satori_core::manager::{FeedEvent, FeedRx, Live, ParentNote, Profile, SuppressedNotif};
use satori_core::nip::{comment, nip10};
use serde::Deserialize;
use tokio::time::Instant;

use crate::pages::actions::{Mine, oob};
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
            tokio::select! {
                _ = tokio::time::sleep(RECHECK) => {}
                _ = app.notif_check.notified() => {}
            }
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
    /// The list is on the page, by its number in [`Waiting`]: wait for what
    /// the relays add to it.
    rest: Option<u64>,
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
        return if let Some(of) = q.rest {
            rest(&app, &q, of).await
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
        page.whole()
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
    /// When the page was drawn, which is also its name.
    of: u64,
    since: Instant,
    rx: FeedRx,
    parents: Parents,
    list: Option<(Vec<Event>, Vec<Profile>)>,
    /// What the page shows.
    shown: Vec<Shown>,
}
pub type Pending = Option<Waiting>;

/// A piece on the page: its id, and its markup as a number.
type Shown = (String, u64);

/// A page comes back for the rest at once; one that didn't never will.
const PENDING_KEPT: Duration = Duration::from_secs(20);

/// The list as the store has it, and the piece that asks for the rest.
async fn saved(app: &App, q: &NotifQuery) -> Markup {
    let mut got = read(app.core.notifications(), RELAY_READ, false).await;
    let (rx, list) = (got.rx.take(), got.list.clone());
    // Finer than a second: two tabs can open in one.
    let of = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |t| t.as_micros() as u64);
    let stage = match got.done {
        true => Stage::Final,
        false => Stage::Saved(of),
    };
    let mut parents = Parents::default();
    let page = draw(app, q, got, stage, &mut parents).await;
    *app.notif_pending.lock().unwrap() = rx.map(|rx| Waiting {
        of,
        since: Instant::now(),
        rx,
        parents,
        list,
        shown: page.items.iter().map(Item::shown).collect(),
    });
    page.whole()
}

/// What the relays added to list `of`. Only new and changed rows are sent,
/// so nothing the reader has in view moves, and what they opened stays open.
async fn rest(app: &App, q: &NotifQuery, of: u64) -> Response {
    let pending = app.notif_pending.lock().unwrap().take_if(|w| w.of == of);
    let pending = pending.filter(|w| w.since.elapsed() < PENDING_KEPT);
    let Some(w) = pending else {
        // Another page has been drawn since: this one gets the whole list.
        let got = read(app.core.notifications(), RELAY_READ, true).await;
        let page = draw(app, q, got, Stage::Final, &mut Parents::default()).await;
        return for_asker(shell::fragment(page.whole()), "closest #notifs");
    };
    let mut parents = w.parents;
    let mut got = read(w.rx, RELAY_READ, true).await;
    // The core sends nothing more when the relays had nothing to add.
    got.list = got.list.or(w.list);
    let page = draw(app, q, got, Stage::Final, &mut parents).await;
    let body = html! {
        (added(&w.shown, &page.items))
        (page.after)
        (beside(&page.chips))
        (beside(&page.receipts))
    };
    // Not into a list picked since: that one's own answer is on its way.
    for_asker(shell::fragment(body), "this")
}

/// The items a page lacks, each before the one it goes above, and those
/// that read differently now. What goes below them all comes last, for the
/// place of the piece that asked.
fn added(shown: &[Shown], items: &[Item]) -> Markup {
    let shown: HashMap<&str, u64> = shown.iter().map(|(id, h)| (id.as_str(), *h)).collect();
    let mut waiting: Vec<&Item> = Vec::new();
    html! {
        @for item in items {
            @if let Some(was) = shown.get(item.id.as_str()) {
                @if !waiting.is_empty() {
                    div h-oob="before" id=(item.id) { @for new in waiting.drain(..) { (new.html) } }
                }
                @if *was != item.shown().1 { (oob(item.html.clone())) }
            } @else {
                ({ waiting.push(item); "" })
            }
        }
        @for new in waiting { (new.html) }
    }
}

/// A piece merged into the one with its id, which stays as open as it was.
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
fn asking(q: &NotifQuery, of: u64, floor: Option<u64>) -> Markup {
    let (win, _) = window(q);
    let here = address(win, q.only.as_deref().and_then(What::from_key));
    let mut url = format!("{here}&list=true&rest={of}&col={}", q.col);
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
    /// What the store has; the relays are still being asked, for the page
    /// with this number.
    Saved(u64),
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
    /// The headings and rows.
    items: Vec<Item>,
    /// What the list says below them.
    after: Markup,
    receipts: Markup,
}

impl Drawn {
    fn whole(&self) -> Markup {
        html! {
            div id="notifs" {
                (self.strip)
                @for item in &self.items { (item.html) }
                (self.after)
                (self.receipts)
            }
        }
    }
}

/// A heading or a row, in an element with an id of its own: a column beside
/// this one can show the same post, under the post's id.
struct Item {
    id: String,
    html: Markup,
}

impl Item {
    fn new(id: String, what: Markup) -> Self {
        let html = html! { div class="notif-item" id=(id) { (what) } };
        Item { id, html }
    }

    fn shown(&self) -> Shown {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        self.html.0.hash(&mut hash);
        (self.id.clone(), hash.finish())
    }
}

/// The list: newest first, split into New and Earlier.
async fn draw(app: &App, q: &NotifQuery, got: Got, stage: Stage, parents: &mut Parents) -> Drawn {
    let complete = got.done && !got.failed;
    let Some((mut notes, list_profiles)) = got.list else {
        return Drawn {
            strip: html! {},
            chips: html! {},
            items: vec![],
            after: html! {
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
        Stage::Saved(_) => PARENTS_FIRST,
        Stage::Final => PARENTS_READ,
    };
    let parents = parents.read(app, parent_ids, wait).await;
    let me = app.core.pubkey();
    let seen_before = app.notif_seen_before.load(Ordering::SeqCst);
    let split = notes
        .iter()
        .position(|ev| ev.created_at.as_secs() <= seen_before)
        .unwrap_or(notes.len());
    let mut items: Vec<Item> = Vec::new();
    for (ix, ev) in notes.iter().enumerate() {
        let heading = |id: &str, text: &str| {
            Item::new(id.into(), html! { h2 class="section-label" { (text) } })
        };
        if ix == split && split > 0 {
            items.push(heading("notifs-earlier", "Earlier"));
        } else if ix == 0 && split > 0 {
            items.push(heading("notifs-new", "New"));
        }
        items.push(Item::new(
            format!("n-{}", ev.id.to_hex()),
            row(app, ev, &profiles, &parents, me, &mine),
        ));
    }
    let after = html! {
        @if notes.is_empty() && stage == Stage::Final {
            p class="state" {
                @if only.is_some() || secs < WINDOWS[2].1 { "Nothing in this time." }
                @else { "Nothing yet. Replies, mentions and zaps on your posts show up here." }
            }
        }
        @if let Stage::Saved(of) = stage {
            (asking(q, of, notes.last().map(|ev| ev.created_at.as_secs())))
        } @else if !complete {
            (unfinished(q))
        }
    };
    let chips = chips(win, only, &counts, q.col);
    Drawn {
        strip: strip(win, only, &chips, q.col),
        chips,
        items,
        after,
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
        let mut last = app.notif_parents.lock().unwrap();
        *last = self.known(&last, &ids);
        last.clone()
    }

    fn known(
        &self,
        last: &HashMap<String, ParentNote>,
        ids: &[String],
    ) -> HashMap<String, ParentNote> {
        let mut known = match self.rx {
            Some(_) => last.clone(),
            // The core has answered for all of them: one it left out is
            // deleted, or gone.
            None => HashMap::new(),
        };
        known.extend(self.found.clone());
        known.retain(|id, _| ids.contains(id));
        known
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
        9735 | SCRUPLE_ZAP => What::Zap,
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
        9735 | SCRUPLE_ZAP | 1018 | 16 | 6 => tag("e", false),
        7 => tag("e", true),
        _ => None,
    }
}

/// A zap in Scruple eCash. The core only passes on claimed ones.
const SCRUPLE_ZAP: u16 = satori_core::scruple::proto::KIND_ZAP;

/// What a zap says and brought: its amount, in its own unit, and message.
struct Zapped {
    amount: Option<String>,
    message: String,
}

fn zapped(app: &App, ev: &Event) -> Zapped {
    if u16::from(ev.kind) == SCRUPLE_ZAP {
        return Zapped {
            // What arrived, not what the event says.
            amount: app
                .core
                .claimed_grains(&ev.id)
                .map(crate::pages::scruple::grains),
            message: ev.content.clone(),
        };
    }
    let z = satori_core::notifications::parse_zap_receipt(ev);
    Zapped {
        amount: (z.sats > 0).then(|| render::sats(z.sats)),
        message: z.message,
    }
}

/// What they did, in words: "replied", "reacted", "zapped 21 sats".
fn verb(ev: &Event, zap: Option<&Zapped>) -> String {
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
        What::Zap => match zap.and_then(|z| z.amount.as_deref()) {
            None => "zapped".to_string(),
            Some(n) => format!("zapped {n}"),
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
    app: &App,
    ev: &Event,
    profiles: &HashMap<PublicKey, Profile>,
    parents: &HashMap<String, ParentNote>,
    me: Option<PublicKey>,
    mine: &Mine,
) -> Markup {
    let who = actor(ev);
    let kind = what(ev);
    let zap = (kind == What::Zap).then(|| zapped(app, ev));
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

    /// Rows on the page aren't sent again: that would close a menu open in
    /// one of them.
    #[test]
    fn the_rest_adds_only_what_the_page_lacks() {
        let item = |id: &str, text: &str| Item::new(id.into(), html! { p { (text) } });
        let shown: Vec<Shown> = [item("b", "Bob"), item("d", "Dan"), item("e", "Eve")]
            .iter()
            .map(Item::shown)
            .collect();
        let now = [
            item("a", "Alice"),
            item("b", "Bob"),
            item("c", "Carol"),
            item("d", "Dan, renamed"),
            item("e", "Eve"),
            item("f", "Frank"),
        ];
        assert_eq!(
            added(&shown, &now).into_string(),
            [
                "<div h-oob=\"before\" id=\"b\">",
                &now[0].html.0,
                "</div><div h-oob=\"before\" id=\"d\">",
                &now[2].html.0,
                "</div>",
                &oob(now[3].html.clone()).0,
                &now[5].html.0,
            ]
            .concat()
        );
        assert_eq!(added(&shown[..1], &now[1..2]).into_string(), "");
        // The count and what was held back merge into what is there.
        let receipts = beside(&receipts(&[], &HashMap::new())).0;
        assert!(receipts.starts_with("<details h-oob=\"morph\" id="));
        let chips = chips("7d", None, &[1; What::ALL.len()], false);
        assert!(beside(&chips).0.starts_with("<div h-oob=\"morph\" id="));
    }

    #[test]
    fn an_empty_list_doesnt_load_forever_without_javascript() {
        let html = asking(&NotifQuery::default(), 5, None).into_string();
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
        let note = ParentNote {
            author: Keys::generate().public_key(),
            snippet: "words".into(),
        };
        let last = HashMap::from([("a".to_string(), note)]);
        parents.settle(soon()).await;
        assert_eq!(parents.known(&last, &["a".into()]).len(), 1, "still asking");
        // It found nothing, and says so by hanging up.
        drop(tx);
        parents.settle(soon()).await;
        assert!(parents.known(&last, &["a".into()]).is_empty());
    }

    #[test]
    fn the_rest_is_asked_for_as_shown() {
        let q = NotifQuery {
            window: Some("24h".into()),
            only: Some("zaps".into()),
            col: true,
            ..Default::default()
        };
        let html = asking(&q, 5, Some(7)).into_string();
        assert!(
            html.contains("/notifications?window=24h&amp;only=zaps&amp;list=true&amp;rest=5&amp;col=true&amp;floor=7"),
            "{html}"
        );
        assert!(html.contains("<noscript>"), "{html}");
    }
}
