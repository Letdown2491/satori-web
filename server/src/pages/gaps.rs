//! Where posts may be missing (#45, desktop's #105 and D183). The core says
//! which parts of a page's period no relay answered for; each is a row in
//! the timeline, with a link that asks again.
//!
//! Home shows what the store has before the relays answer, so its first page
//! often comes without that verdict. The read goes on ([`Readings`]), the
//! page asks for the rest of it once it has loaded, and [`check`] puts the
//! rows in, with the posts that came since.
//!
//! Both answers place things by the posts the page says it shows, with their
//! dates, and by the anchor above each. They go nowhere when the piece that
//! asked has left the page (a relative `H-Retarget`; helm.js then drops the
//! answer), or a slow one would land in the feed that replaced it.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::checked::Span;
use satori_core::manager::FeedRx;
use serde::Deserialize;
use tokio::time::Instant;

use crate::auth;
use crate::pages::actions::{Mine, is_key, key, oob};
use crate::pages::home::{self, Feed, HomeQuery, Place, Source};
use crate::pages::post::{self, Gathered, Reading};
use crate::render;
use crate::shell::{self, Nav};
use crate::state::Shared;

/// How long to wait for the core to fill a period. It starts no new round
/// after 12 seconds, and a round takes a few.
pub const FILL_READ: Duration = Duration::from_secs(30);

/// The feed a list belongs to, for its rows' links and its anchors' ids.
pub struct Slot<'a> {
    pub feed: &'a Feed,
    pub place: Place,
    /// The feed's newest page, which may be shown before the relays answer.
    pub first: bool,
    /// The read this page shows the start of, when there's more to come.
    pub reading: Option<u64>,
}

/// A page's read of its feed, kept while the relays are still answering.
pub struct Kept {
    pub reading: Reading,
    started: Instant,
    /// It reads back to the last post on the page. A first read covers the
    /// newest page, which starts higher once new posts have come.
    anchored: bool,
    /// It took over from a first read that had gone quiet.
    hurried: bool,
}

/// A first read this long without its verdict is waiting on something else,
/// such as a signer: after the server starts, it reads your private lists
/// first. A plain refresh doesn't.
const QUIET: Duration = Duration::from_secs(6);

impl Kept {
    /// The newest page of a feed.
    pub fn first(rx: FeedRx) -> Self {
        Self {
            reading: Reading::new(rx),
            started: Instant::now(),
            anchored: false,
            hurried: false,
        }
    }

    /// Read on for `wait`. `shown` is the last post on the page. `refresh`
    /// starts a read down to that post, when this one won't say enough.
    pub async fn on(
        &mut self,
        refresh: impl FnOnce(Option<u64>) -> FeedRx,
        shown: Option<u64>,
        wait: Duration,
    ) {
        self.reading.on(wait).await;
        let short = !self.anchored && !self.reading.covers(shown);
        let quiet = !self.anchored && !self.hurried && !self.reading.done();
        let quiet = quiet && self.started.elapsed() >= QUIET;
        if short || quiet {
            *self = Self {
                anchored: shown.is_some(),
                hurried: true,
                ..Self::first(refresh(shown))
            };
            self.reading.on(wait).await;
        }
    }

    /// Read until there's no more to come, for a page that can't come back.
    pub async fn whole(&mut self, refresh: impl Fn(Option<u64>) -> FeedRx) {
        let start = Instant::now();
        while start.elapsed() < FILL_READ {
            let shown = self.reading.oldest();
            self.on(&refresh, shown, STEP).await;
            if !self.open(self.reading.oldest()) {
                break;
            }
        }
        // It has had its time.
        self.started = self.started.min(start);
    }

    /// There's more to come for a page that ends at `shown`.
    pub fn open(&self, shown: Option<u64>) -> bool {
        let done = self.reading.done() && (self.anchored || self.reading.covers(shown));
        !done && self.started.elapsed() < FILL_READ
    }
}

/// Without a verdict, posts may be missing anywhere since the last one shown.
pub fn assume(g: &mut Gathered, bottom: u64) {
    if g.gaps.is_none() && !g.complete {
        g.gaps = Some(vec![(bottom + 1, Timestamp::now().as_secs())]);
    }
}

/// The reads of the pages shown last, each for its page to come back to.
#[derive(Default)]
pub struct Readings {
    last: u64,
    kept: Vec<(u64, String, Kept)>,
}

/// More than a screen of columns, twice. A page whose read is gone asks
/// again.
const READINGS: usize = 16;

impl Readings {
    pub fn clear(&mut self) {
        self.kept.clear();
    }

    pub fn keep(&mut self, feed: &Feed, kept: Kept) -> u64 {
        self.kept
            .retain(|(_, _, kept)| kept.started.elapsed() < FILL_READ * 2);
        if self.kept.len() == READINGS {
            self.kept.remove(0);
        }
        // From the clock, so a page from before a restart never names one
        // of these.
        self.last = Timestamp::now().as_secs().max(self.last + 1);
        self.kept.push((self.last, feed.query(), kept));
        self.last
    }

    fn take(&mut self, id: u64, feed: &Feed) -> Option<Kept> {
        let of = feed.query();
        let at = self
            .kept
            .iter()
            .position(|(kept, feed, _)| *kept == id && *feed == of)?;
        Some(self.kept.remove(at).2)
    }
}

/// A post on the page: its key and its date.
#[derive(Clone, PartialEq, Debug)]
pub struct Shown {
    key: String,
    at: u64,
}

impl Shown {
    fn of(ev: &Event) -> Self {
        Shown {
            key: key(&ev.id),
            at: ev.created_at.as_secs(),
        }
    }

    /// Posts as an address names them, and back. Anything odd is left out.
    fn write<'a>(posts: impl IntoIterator<Item = &'a Shown>) -> String {
        let posts: Vec<String> = posts
            .into_iter()
            .map(|s| format!("{}{:08x}", s.key, s.at.min(u32::MAX.into())))
            .collect();
        posts.join(",")
    }

    fn read(text: &str) -> Vec<Shown> {
        let one = |s: &str| {
            let (key, at) = s.split_at_checked(s.len().checked_sub(8)?)?;
            let at = u32::from_str_radix(at, 16).ok()?.into();
            is_key(key).then(|| Shown {
                key: key.to_owned(),
                at,
            })
        };
        text.split(',').filter_map(one).collect()
    }
}

impl Slot<'_> {
    /// Only the posts of people you follow are checked for gaps.
    fn tracked(&self) -> bool {
        self.feed.source == Source::Follows
    }

    /// `path`, for this feed in this place. Ends ready for more.
    fn url(&self, path: &str) -> String {
        let mut url = format!("{path}?");
        for part in [self.feed.query(), self.place.query()] {
            if !part.is_empty() {
                url.push_str(&part);
                url.push('&');
            }
        }
        url
    }

    fn anchor_id(&self, key: &str) -> String {
        format!("before{}-{key}", self.place.suffix())
    }

    /// An unseen mark above a post, for pieces that arrive later to go to.
    /// Not the post's own id: two columns can show the same post.
    fn anchor(&self, key: &str) -> Markup {
        html! { div hidden id=(self.anchor_id(key)) {} }
    }
}

/// Where rows go in a list dated `times` (newest first): above the first
/// post older than the gap, as on desktop. Gaps with no post between them
/// share a row. When the list `ends` there, a gap that goes on below its
/// last post is in two parts, so the end says so too.
fn rows(times: &[u64], gaps: &[Span], ends: bool) -> Vec<(usize, Span)> {
    let mut rows: Vec<(usize, Span)> = Vec::new();
    for gap in gaps.iter().rev() {
        let at = times.partition_point(|t| *t >= gap.1);
        match rows.last_mut() {
            Some((ix, row)) if *ix == at => row.0 = gap.0,
            _ => rows.push((at, *gap)),
        }
    }
    if let (true, Some(oldest), Some((at, row))) = (ends, times.last(), rows.last_mut())
        && *at < times.len()
        && row.0 < *oldest
    {
        let below = (row.0, *oldest);
        row.0 = *oldest;
        rows.push((times.len(), below));
    }
    rows
}

/// A row's link needs to know what is on the page around it.
struct Around<'a> {
    /// The posts there, newest first.
    posts: &'a [Shown],
    /// What a gap below them all goes above.
    end: &'a str,
    /// The newest post the new posts pill counts from.
    since: Option<u64>,
}

/// The row where posts may be missing.
fn row(slot: &Slot, gap: Span, unanswered: bool, around: &Around) -> Markup {
    // Above the newest post, it covers everything since: the pill can then
    // count from after what it loads, and miss nothing in between.
    let since = around.since.filter(|s| *s < gap.1);
    let gap = (since.map_or(gap.0, |s| gap.0.min(s)), gap.1);
    let id = format!("gap{}-{}-{}", slot.place.suffix(), gap.0, gap.1);
    let within = around
        .posts
        .iter()
        .filter(|s| (gap.0..=gap.1).contains(&s.at));
    let next = around
        .posts
        .iter()
        .find(|s| s.at < gap.0)
        .map_or(around.end, |s| &s.key);
    let mut url = slot.url("/missing");
    url.push_str(&format!(
        "from={}&to={}&next={next}&seen={}",
        gap.0,
        gap.1,
        Shown::write(within)
    ));
    if let Some(since) = since {
        url.push_str(&format!("&since={since}"));
    }
    let (note, label) = if unanswered {
        ("The relays didn't answer.", "Try again")
    } else {
        ("Some posts may be missing here.", "Load missing posts")
    };
    html! {
        div class="gap" id=(id) {
            span class="gap-idle" { (note) }
            a class="gap-idle" href=(url) h-get=(url) h-target={ "#" (id) } h-swap="outer" h-push-url="false" h-indicator={ "#" (id) } { (label) }
            span class="gap-busy" role="status" { "Loading missing posts…" }
        }
    }
}

/// A list's posts, with a row at each gap. Also says whether the list ends
/// in one, which then stands in for "Caught up."
pub fn cards(g: &Gathered, mine: &Mine, slot: &Slot) -> (Markup, bool) {
    let card = |ev: &Event| post::card(ev, &g.profiles, post::Place::Feed, Some(mine));
    if !slot.tracked() {
        return (html! { @for ev in &g.notes { (card(ev)) } }, false);
    }
    let posts: Vec<Shown> = g.notes.iter().map(Shown::of).collect();
    let times: Vec<u64> = posts.iter().map(|s| s.at).collect();
    let end = end_key(times.last().copied().unwrap_or(0));
    let around = Around {
        posts: &posts,
        end: &end,
        since: times.first().copied().filter(|_| slot.first),
    };
    let mut gaps = g.gaps.clone().unwrap_or_default();
    let ends = g.has_more == Some(false);
    if let (false, Some(oldest)) = (ends, times.last()) {
        // The next page starts at the last post, and has what is below it.
        clip(&mut gaps, *oldest);
    }
    let rows = rows(&times, &gaps, ends);
    let at = |ix: usize| {
        let gap = rows.iter().find(|(at, _)| *at == ix).map(|(_, gap)| *gap);
        html! { @if let Some(gap) = gap { (row(slot, gap, false, &around)) } }
    };
    let list = html! {
        @if let Some(id) = slot.reading { (later(slot, id, &posts, false)) }
        @for (ix, ev) in g.notes.iter().enumerate() {
            (at(ix))
            (slot.anchor(&posts[ix].key))
            (card(ev))
        }
        (at(times.len()))
        (slot.anchor(&end))
    };
    (list, rows.iter().any(|(ix, _)| *ix == times.len()))
}

fn end_key(oldest: u64) -> String {
    format!("end-{oldest}")
}

/// Leave out what is at or below `from`.
fn clip(gaps: &mut Vec<Span>, from: u64) {
    gaps.retain_mut(|gap| {
        gap.0 = gap.0.max(from + 1);
        gap.0 <= gap.1
    });
}

/// Asks for what the page was shown too early to know: at once, then
/// `again` every so often, so a slow relay doesn't hold on to one of the
/// browser's few connections. With no posts yet, it stands in for them.
pub fn later(slot: &Slot, reading: u64, posts: &[Shown], again: bool) -> Markup {
    let mut url = slot.url("/missing/check");
    url.push_str(&format!("reading={reading}&seen={}", Shown::write(posts)));
    let trigger = if again { "load delay:2s" } else { "load" };
    let whole = slot.feed.url();
    let whole = format!("{whole}{}wait=true", if whole == "/" { "?" } else { "&" });
    html! {
        div h-get=(url) h-trigger=(trigger) h-target="this" h-swap="outer" h-push-url="false" {
            @if posts.is_empty() { div class="needs-js" { (render::skeleton("Loading posts…")) } }
            noscript {
                p class="state quiet" { "The relays may have more. " a href=(whole) { "Check them" } }
            }
        }
    }
}

/// How long one [`check`] waits for the relays.
const STEP: Duration = Duration::from_secs(1);

#[derive(Deserialize)]
pub struct MissingQuery {
    from: u64,
    to: u64,
    /// The posts the page already shows in that period.
    #[serde(default)]
    seen: String,
    /// What comes after it on the page.
    #[serde(default)]
    next: String,
    /// The post the new posts pill counts from.
    since: Option<u64>,
    col: Option<usize>,
    r#type: Option<String>,
}

#[derive(Deserialize)]
pub struct CheckQuery {
    /// The page's read, by its number in [`Readings`].
    reading: u64,
    /// Every post on the page.
    #[serde(default)]
    seen: String,
    col: Option<usize>,
    r#type: Option<String>,
}

fn feed(ty: Option<String>) -> Feed {
    Feed::from(&HomeQuery {
        r#type: ty,
        ..Default::default()
    })
}

fn place(col: Option<usize>) -> Place {
    col.map_or(Place::Home, Place::Column)
}

/// Another site's link could make this server ask relays for years of posts.
fn refused() -> Response {
    (StatusCode::FORBIDDEN, "Cross-site request refused.").into_response()
}

/// GET /missing: the posts in a gap. From its row, they go where they
/// belong on the page; without JavaScript, they're a page of their own.
pub async fn load(
    State(app): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<MissingQuery>,
) -> Response {
    if !auth::same_origin(&headers) {
        return refused();
    }
    let feed = feed(q.r#type);
    let gap = (q.from.min(q.to), q.to);
    let mut g = post::gather_all(app.core.load_gap(gap, feed.kinds()), FILL_READ).await;
    // No verdict: nothing is known that wasn't before.
    let gaps = g.gaps.take().unwrap_or_else(|| vec![gap]);
    let unanswered = gaps
        .last()
        .is_some_and(|left| left.1 == gap.1)
        .then_some(gap.1);
    let mine = Mine::now(&app);
    if !shell::is_fragment_request(&headers) {
        post::fill_profiles(&app.core, &mut g).await;
        g.gaps = Some(gaps);
        // Nothing comes below it, so what is left there is said there.
        g.has_more = Some(false);
        let slot = Slot {
            feed: &feed,
            place: Place::Home,
            first: false,
            reading: None,
        };
        let (list, _) = cards(&g, &mine, &slot);
        let body = html! {
            h1 class="visually-hidden" { "Missing posts" }
            @if unanswered.is_some() {
                p class="state quiet" role="status" { "The relays didn't answer for all of it." }
            } @else if g.notes.is_empty() {
                p class="state" role="status" { "No posts were missing here." }
            }
            div class="feed" { (list) (post::counts_loader(&g.notes)) }
            p class="state" { a href=(feed.url()) { "Back to the newest posts" } }
        };
        return varied(shell::page(&app, "Missing posts", Nav::Home, body));
    }
    let slot = Slot {
        feed: &feed,
        place: place(q.col),
        first: false,
        reading: None,
    };
    let shown = Shown::read(&q.seen);
    drop_shown(&mut g, &shown);
    post::fill_profiles(&app.core, &mut g).await;
    let next = match q.next.strip_prefix("end-").map(str::parse::<u64>) {
        Some(Ok(at)) => end_key(at),
        _ if is_key(&q.next) => q.next.clone(),
        _ => String::new(),
    };
    let newest = g.notes.first().map(|e| e.created_at.as_secs());
    let since = q.since.filter(|s| gap.0 <= *s);
    // They aren't new posts, so the pill counts from after them.
    let pill = match (since, newest) {
        (Some(since), Some(newest)) if newest > since => {
            oob(home::new_posts(&app, &feed, Some(newest), 0, slot.place))
        }
        _ => html! {},
    };
    let around = Around {
        posts: &shown,
        end: &next,
        since: since.map(|s| newest.map_or(s, |n| n.max(s))),
    };
    let body = html! {
        (insert(&g, &gaps, &mine, &slot, &around, unanswered))
        (pill)
    };
    varied(for_asker(shell::fragment(body), "closest .gap"))
}

/// GET /missing/check: what the relays said after the page was shown. Rows
/// for what they didn't answer for, and the posts they had that belong
/// between the ones shown. Newer posts are the pill's. A page that was
/// still empty gets its posts.
pub async fn check(
    State(app): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<CheckQuery>,
) -> Response {
    if !auth::same_origin(&headers) {
        return refused();
    }
    let (feed, place) = (feed(q.r#type), place(q.col));
    let shown = Shown::read(&q.seen);
    let bottom = shown.last().map(|s| s.at);
    let kept = app.readings.lock().unwrap().take(q.reading, &feed);
    let refresh = |shown| app.core.refresh(feed.kinds(), shown);
    let mut kept = kept.unwrap_or_else(|| Kept {
        anchored: bottom.is_some(),
        ..Kept::first(refresh(bottom))
    });
    kept.on(refresh, bottom, STEP).await;
    let here = |body| for_asker(shell::fragment(body), "this");
    if shown.is_empty() && (!kept.reading.is_empty() || !kept.open(None)) {
        return here(home::draw(&app, &feed, place, kept).await);
    }
    let mut slot = Slot {
        feed: &feed,
        place,
        first: false,
        reading: None,
    };
    if kept.open(bottom) {
        let id = app.readings.lock().unwrap().keep(&feed, kept);
        return here(later(&slot, id, &shown, true));
    }
    let (Some(top), Some(bottom)) = (shown.first().map(|s| s.at), bottom) else {
        return here(html! {});
    };
    slot.first = true;
    let mut g = kept.reading.page();
    let gaps = late(&mut g, &shown, top, bottom);
    post::fill_profiles(&app.core, &mut g).await;
    let around = Around {
        posts: &shown,
        end: &end_key(bottom),
        since: Some(top),
    };
    here(insert(&g, &gaps, &Mine::now(&app), &slot, &around, None))
}

/// Keep the posts that belong between the ones shown, and say where some
/// may still be missing.
fn late(g: &mut Gathered, shown: &[Shown], top: u64, bottom: u64) -> Vec<Span> {
    assume(g, bottom);
    let mut gaps = g.gaps.take().unwrap_or_default();
    if g.restarted && g.looked_from > bottom + 1 {
        // So much is new that the read stopped above the posts shown.
        gaps.insert(0, (bottom + 1, g.looked_from - 1));
    }
    // The next page starts in the last post's second.
    clip(&mut gaps, bottom);
    drop_shown(g, shown);
    g.notes
        .retain(|e| (bottom + 1..=top).contains(&e.created_at.as_secs()));
    gaps
}

/// Leave out what the page has: the posts it shows, and any other card of
/// the same post, such as another repost.
fn drop_shown(g: &mut Gathered, shown: &[Shown]) {
    let keys: HashSet<&str> = shown.iter().map(|s| s.key.as_str()).collect();
    // A repost that only names its post hasn't been filled in yet.
    let about = |ev: &Event| {
        let named = || {
            ev.tags
                .event_ids()
                .next()
                .filter(|_| post::is_repost(ev.kind))
        };
        match post::shown_id(ev) {
            id if id == ev.id => named().unwrap_or(id),
            id => id,
        }
    };
    let here: HashSet<EventId> = g
        .notes
        .iter()
        .filter(|ev| keys.contains(key(&ev.id).as_str()))
        .map(about)
        .collect();
    g.notes
        .retain(|ev| !keys.contains(key(&ev.id).as_str()) && !here.contains(&about(ev)));
}

/// The posts in `fresh` and the rows, each sent to the anchor of the shown
/// post it goes above, or to `page.end` below them all. `unanswered` is the
/// end of a gap that was just asked about.
fn insert(
    fresh: &Gathered,
    gaps: &[Span],
    mine: &Mine,
    slot: &Slot,
    page: &Around,
    unanswered: Option<u64>,
) -> Markup {
    let mut all: Vec<(Shown, Option<&Event>)> = page
        .posts
        .iter()
        .map(|s| (s.clone(), None))
        .chain(fresh.notes.iter().map(|ev| (Shown::of(ev), Some(ev))))
        .collect();
    // The page's own order (`Reading::page`).
    all.sort_by(|(a, _), (b, _)| (Reverse(a.at), &a.key).cmp(&(Reverse(b.at), &b.key)));
    let posts: Vec<Shown> = all.iter().map(|(s, _)| s.clone()).collect();
    let times: Vec<u64> = posts.iter().map(|s| s.at).collect();
    let around = Around {
        posts: &posts,
        end: page.end,
        since: page.since,
    };
    let rows = rows(&times, gaps, false);
    let mut out: Vec<Markup> = Vec::new();
    let mut waiting: Vec<Markup> = Vec::new();
    let mut send = |waiting: &mut Vec<Markup>, to: &str| {
        if !waiting.is_empty() {
            out.push(html! {
                div h-oob="before" id=(slot.anchor_id(to)) { @for m in waiting.drain(..) { (m) } }
            });
        }
    };
    for ix in 0..=all.len() {
        if let Some((_, gap)) = rows.iter().find(|(at, _)| *at == ix) {
            waiting.push(row(slot, *gap, unanswered == Some(gap.1), &around));
        }
        match all.get(ix) {
            Some((shown, None)) => send(&mut waiting, &shown.key),
            Some((new, Some(ev))) => waiting.push(html! {
                (slot.anchor(&new.key))
                (post::card(ev, &fresh.profiles, post::Place::Feed, Some(mine)))
            }),
            None => send(&mut waiting, page.end),
        }
    }
    html! {
        @for m in &out { (m) }
        (post::counts_loader(&fresh.notes))
    }
}

/// An answer for the piece that asked, `closest …` or `this`: dropped when
/// that piece is no longer on the page.
pub fn for_asker(mut res: Response, target: &'static str) -> Response {
    res.headers_mut()
        .insert("H-Retarget", HeaderValue::from_static(target));
    res
}

/// The same address answers with a fragment or a page.
fn varied(mut res: Response) -> Response {
    res.headers_mut()
        .insert(header::VARY, HeaderValue::from_static("H-Request"));
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_sits_where_posts_are_missing() {
        let times = [90, 80, 40, 30];
        let rows = |gaps: &[Span], ends| super::rows(&times, gaps, ends);
        // Between two posts, above the newest, and below the last.
        assert_eq!(rows(&[(41, 79)], false), [(2, (41, 79))]);
        assert_eq!(rows(&[(85, 200)], false), [(0, (85, 200))]);
        assert_eq!(rows(&[(0, 29)], true), [(4, (0, 29))]);
        assert!(rows(&[], true).is_empty());
        // Two between the same posts are one row, which loads both.
        assert_eq!(rows(&[(45, 50), (60, 70)], false), [(2, (45, 70))]);
        // All of it: the end says so too, and each row loads its own part.
        assert_eq!(rows(&[(0, 200)], true), [(0, (30, 200)), (4, (0, 30))]);
        // Unless there are older pages, which have rows of their own.
        assert_eq!(rows(&[(0, 200)], false), [(0, (0, 200))]);
        assert_eq!(super::rows(&[], &[(0, 9)], true), [(0, (0, 9))]);
    }

    fn note(at: u64) -> Event {
        let keys = Keys::generate();
        keys.sign_event(UnsignedEvent::new(
            keys.public_key(),
            Timestamp::from(at),
            Kind::TextNote,
            vec![],
            format!("written at {at}"),
        ))
        .unwrap()
    }

    fn page(notes: &[Event], gaps: Option<Vec<Span>>) -> Gathered {
        Gathered {
            notes: notes.to_vec(),
            gaps,
            ..Default::default()
        }
    }

    /// Where each piece is in the page, in the order given.
    fn in_order(html: &str, pieces: &[String]) {
        let at: Vec<Option<usize>> = pieces.iter().map(|p| html.find(p)).collect();
        assert!(
            at.iter().all(Option::is_some) && at.is_sorted(),
            "{pieces:?} at {at:?} in {html}"
        );
    }

    #[test]
    fn a_list_shows_its_gap_between_the_right_posts() {
        let notes = [note(90), note(40)];
        let feed = Feed::follows();
        let slot = Slot {
            feed: &feed,
            place: Place::Column(2),
            first: true,
            reading: None,
        };
        let g = page(&notes, Some(vec![(41, 89)]));
        let (html, ends) = cards(&g, &Mine::empty(), &slot);
        let html = html.into_string();
        assert!(!ends);
        in_order(
            &html,
            &[
                "written at 90".into(),
                "Load missing posts".into(),
                format!("id=\"before-2-{}\"", key(&notes[1].id)),
                "written at 40".into(),
            ],
        );
        // It says which column it's in, and what comes after it.
        assert!(
            html.contains(&format!(
                "/missing?col=2&amp;from=41&amp;to=89&amp;next={}&amp;seen=\"",
                key(&notes[1].id)
            )),
            "{html}"
        );
        // The answer replaces the row, which has an id for that: helm.js
        // reads "closest" only in a response's headers.
        assert!(
            html.contains("id=\"gap-2-41-89\"") && html.contains("h-target=\"#gap-2-41-89\""),
            "{html}"
        );
        // The relays have answered: nothing more to ask.
        assert!(!html.contains("/missing/check"), "{html}");
        let slot = Slot {
            reading: Some(7),
            ..slot
        };
        let early = cards(&page(&notes, None), &Mine::empty(), &slot).0;
        let early = early.into_string();
        assert!(early.contains("/missing/check?col=2&amp;reading=7&amp;seen="));
        // Without JavaScript, a link reads it all.
        assert!(early.contains("href=\"/?wait=true\""), "{early}");
    }

    #[test]
    fn a_row_above_the_newest_post_covers_all_since_it() {
        let feed = Feed::follows();
        let slot = Slot {
            feed: &feed,
            place: Place::Home,
            first: true,
            reading: None,
        };
        let newest = note(90);
        let g = page(std::slice::from_ref(&newest), Some(vec![(120, 200)]));
        let html = cards(&g, &Mine::empty(), &slot).0.into_string();
        let link = format!(
            "from=90&amp;to=200&amp;next=end-90&amp;seen={}&amp;since=90",
            Shown::write([&Shown::of(&newest)])
        );
        assert!(html.contains(&link), "{html}");
    }

    #[test]
    fn only_feeds_that_are_checked_ask_about_gaps() {
        let feed = Feed::parse("tag=tea");
        let slot = Slot {
            feed: &feed,
            place: Place::Home,
            first: true,
            reading: None,
        };
        let (html, _) = cards(&page(&[note(90)], None), &Mine::empty(), &slot);
        let html = html.into_string();
        assert!(!html.contains("/missing"), "{html}");
        assert!(!html.contains("id=\"before-"), "{html}");
    }

    fn put(
        fresh: &[Event],
        gaps: &[Span],
        shown: &[Event],
        end: &str,
        unanswered: Option<u64>,
    ) -> String {
        let slot = Slot {
            feed: &Feed::follows(),
            place: Place::Home,
            first: false,
            reading: None,
        };
        let posts: Vec<Shown> = shown.iter().map(Shown::of).collect();
        let around = Around {
            posts: &posts,
            end,
            since: None,
        };
        let g = page(fresh, None);
        insert(&g, gaps, &Mine::empty(), &slot, &around, unanswered).into_string()
    }

    fn at(ev: &Event) -> String {
        format!("<div h-oob=\"before\" id=\"before-{}\">", key(&ev.id))
    }

    #[test]
    fn late_posts_go_between_the_ones_shown() {
        let (a, late, b, last) = (note(90), note(70), note(60), note(50));
        let html = put(
            &[late, last],
            &[(10, 45)],
            &[a, b.clone()],
            "end-9",
            Some(45),
        );
        // What's shown isn't sent again.
        assert!(!html.contains("written at 90") && !html.contains("written at 60"));
        in_order(
            &html,
            &[
                at(&b),
                "written at 70".into(),
                "<div h-oob=\"before\" id=\"before-end-9\">".into(),
                "written at 50".into(),
                "The relays didn't answer.".into(),
                "Try again".into(),
            ],
        );
    }

    /// A long gap loads its newest 200 posts first. The posts shown further
    /// down aren't in that answer, and everything used to go below them.
    #[test]
    fn a_partial_load_stays_above_the_posts_below_it() {
        let shown = [note(500), note(100)];
        let html = put(&[note(900), note(800)], &[(90, 799)], &shown, "end-9", None);
        in_order(
            &html,
            &[
                at(&shown[0]),
                "written at 900".into(),
                "written at 800".into(),
                "Load missing posts".into(),
            ],
        );
        assert_eq!(html.matches("h-oob").count(), 1, "{html}");
        // The rest of it knows what the page shows there.
        let seen: Vec<Shown> = shown.iter().map(Shown::of).collect();
        assert!(html.contains(&Shown::write(&seen)), "{html}");
        // No answer at all: the row stays where it was, knowing the same.
        let html = put(&[], &[(90, 999)], &shown, "end-9", Some(999));
        in_order(&html, &[at(&shown[0]), "Try again".into()]);
        assert!(html.contains(&Shown::write(&seen)), "{html}");
    }

    #[test]
    fn posts_of_one_second_keep_the_pages_order() {
        let mut notes: Vec<Event> = (0..6).map(|_| note(50)).collect();
        notes.sort_by_key(|e| e.id);
        let html = put(
            &[notes[2].clone()],
            &[],
            &[notes[0].clone(), notes[1].clone(), notes[4].clone()],
            "end-9",
            None,
        );
        assert!(html.contains(&at(&notes[4])), "{html}");
    }

    #[test]
    fn a_post_the_page_shows_isnt_added_as_another_card() {
        let post = note(30);
        let repost = |at: u64, content: String| {
            let keys = Keys::generate();
            keys.sign_event(UnsignedEvent::new(
                keys.public_key(),
                Timestamp::from(at),
                Kind::Repost,
                vec![Tag::event(post.id)],
                content,
            ))
            .unwrap()
        };
        let shown = repost(60, post.as_json());
        let (bare, other) = (repost(50, String::new()), note(40));
        let mut g = page(&[shown.clone(), bare, other.clone(), post.clone()], None);
        drop_shown(&mut g, &[Shown::of(&shown)]);
        assert_eq!(g.notes, [other]);
    }

    #[test]
    fn a_page_leaves_what_is_below_it_to_the_next() {
        let slot = Slot {
            feed: &Feed::follows(),
            place: Place::Home,
            first: true,
            reading: None,
        };
        let notes = [note(90), note(40)];
        let list = |more| {
            let mut g = page(&notes, Some(vec![(20, 80)]));
            g.has_more = more;
            cards(&g, &Mine::empty(), &slot).0.into_string()
        };
        assert!(list(None).contains("from=41&amp;to=80&amp;next="));
        assert!(list(Some(false)).contains("from=20&amp;to=40&amp;next=end-40"));

        // The same for what comes late.
        let shown: Vec<Shown> = notes.iter().map(Shown::of).collect();
        let (new, late_one, same_second) = (note(95), note(70), note(40));
        let mut g = page(&[new, late_one.clone(), same_second], Some(vec![(20, 80)]));
        assert_eq!(late(&mut g, &shown, 90, 40), [(41, 80)]);
        assert_eq!(g.notes, [late_one]);
        // The read stopped above the page: that is a gap as well.
        let mut g = page(&[note(400)], Some(vec![]));
        (g.restarted, g.looked_from) = (true, 300);
        assert_eq!(late(&mut g, &shown, 90, 40), [(41, 299)]);
        assert!(g.notes.is_empty());
    }

    fn page_of(notes: &[Event]) -> satori_core::manager::FeedPage {
        satori_core::manager::FeedPage {
            notes: notes.to_vec(),
            profiles: vec![],
        }
    }

    /// The first read after a start reads your private lists before it asks
    /// about gaps, and that can wait on a signer nobody is looking at.
    #[tokio::test(start_paused = true)]
    async fn a_read_that_goes_quiet_is_started_again() {
        use satori_core::manager::FeedEvent;
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send(FeedEvent::Loaded(page_of(&[note(90)]))).ok();
        let mut kept = Kept::first(rx);
        kept.reading.first(Duration::from_secs(4)).await;
        let asked = std::cell::RefCell::new(vec![]);
        let answers = |shown| {
            asked.borrow_mut().push(shown);
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            tx.send(FeedEvent::Loaded(page_of(&[note(90)]))).ok();
            let (looked, gaps) = ((90, 200), vec![(100, 150)]);
            tx.send(FeedEvent::Gaps { looked, gaps }).ok();
            rx
        };
        let mut steps = 0;
        while kept.open(Some(90)) {
            kept.on(answers, Some(90), STEP).await;
            steps += 1;
        }
        assert_eq!(*asked.borrow(), [Some(90)]);
        assert!(steps < 8, "{steps}");
        assert_eq!(kept.reading.page().gaps, Some(vec![(100, 150)]));
    }

    /// New posts move the newest page up, so its verdict leaves out the
    /// posts at the bottom of the page shown.
    #[tokio::test(start_paused = true)]
    async fn a_verdict_reaches_back_to_the_last_post_shown() {
        use satori_core::manager::FeedEvent;
        let said = |from: u64| {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            tx.send(FeedEvent::Loaded(page_of(&[note(from)]))).ok();
            let (looked, gaps) = ((from, 200), vec![]);
            tx.send(FeedEvent::Gaps { looked, gaps }).ok();
            rx
        };
        let mut kept = Kept::first(said(120));
        kept.reading.on(STEP).await;
        assert!(kept.open(Some(90)) && !kept.open(Some(120)));
        kept.on(|shown| said(shown.unwrap()), Some(90), STEP).await;
        assert!(!kept.open(Some(90)));
        assert_eq!(kept.reading.page().looked_from, 90);
        // One that still stops short isn't asked for ever.
        let mut kept = Kept::first(said(120));
        kept.on(|_| said(120), Some(90), STEP).await;
        assert!(!kept.open(Some(90)));
    }

    #[tokio::test(start_paused = true)]
    async fn no_verdict_is_said_not_hidden() {
        let silent = |_: Option<u64>| {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            tokio::spawn(async move {
                tokio::time::sleep(FILL_READ * 5).await;
                drop(tx);
            });
            rx
        };
        let mut kept = Kept::first(silent(None));
        let start = Instant::now();
        kept.whole(silent).await;
        assert!(
            start.elapsed() < FILL_READ + STEP * 3,
            "{:?}",
            start.elapsed()
        );
        assert!(!kept.open(None));
        let mut g = page(&[note(90)], None);
        let gaps = late(&mut g, &[], 90, 40);
        assert_eq!((gaps.len(), gaps[0].0), (1, 41));
        // A feed that ended without one has none to give.
        g.complete = true;
        g.gaps = None;
        assert!(late(&mut g, &[], 90, 40).is_empty());
    }

    #[test]
    fn a_page_comes_back_to_its_own_read() {
        let kept = || Kept::first(tokio::sync::mpsc::unbounded_channel().1);
        let (all, notes) = (Feed::follows(), Feed::parse("type=notes"));
        let mut readings = Readings::default();
        let (a, b) = (readings.keep(&all, kept()), readings.keep(&notes, kept()));
        assert_ne!(a, b);
        assert!(readings.take(a, &notes).is_none(), "another feed's");
        assert!(readings.take(a, &all).is_some());
        assert!(readings.take(a, &all).is_none(), "taken once");
        for _ in 0..50 {
            readings.keep(&all, kept());
        }
        assert_eq!(readings.kept.len(), READINGS);
    }

    #[test]
    fn a_slow_answer_goes_only_to_the_piece_that_asked() {
        // Relative targets: helm.js drops the answer when it's gone.
        let res = for_asker(shell::fragment(html! {}), "closest .gap");
        assert_eq!(res.headers()["H-Retarget"], "closest .gap");
    }

    #[test]
    fn an_address_names_only_posts() {
        let posts = [note(90), note(1_790_000_000)].map(|e| Shown::of(&e));
        assert_eq!(Shown::read(&Shown::write(&posts)), posts);
        for bad in [
            "",
            "0123",
            "\"><script>aaaaaaaaaaaaaa",
            "ééééééééééééé",
            "0123456789abcdeg0000000a",
        ] {
            assert!(Shown::read(bad).is_empty(), "{bad}");
        }
    }
}
