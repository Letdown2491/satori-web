//! Where posts may be missing (#45, desktop's #105 and D183). The core says
//! which parts of a page's period no relay answered for; each is a row in
//! the timeline, with a link that asks again.
//!
//! Home shows what the store has before the relays answer, so its first page
//! often comes without that verdict. The page then asks for it once it has
//! loaded, and [`check`] puts the rows in, with the posts that came since.
//! Both answers place things by the anchors each post carries, so what a
//! reader has on screen stays in order.

use std::collections::HashSet;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::Response;
use maud::{Markup, PreEscaped, html};
use nostr::prelude::*;
use satori_core::checked::Span;
use serde::Deserialize;

use crate::pages::actions::{Mine, key};
use crate::pages::home::{self, Feed, HomeQuery, Place, Source};
use crate::pages::post::{self, Gathered};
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
    /// Each post there: its key and its date, newest first.
    posts: &'a [(String, u64)],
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
    let seen: Vec<&str> = around
        .posts
        .iter()
        .filter(|(_, at)| (gap.0..=gap.1).contains(at))
        .map(|(key, _)| key.as_str())
        .collect();
    let next = around
        .posts
        .iter()
        .find(|(_, at)| *at < gap.0)
        .map_or(around.end, |(key, _)| key);
    let mut url = slot.url("/missing");
    url.push_str(&format!(
        "from={}&to={}&next={next}&seen={}",
        gap.0,
        gap.1,
        seen.join(",")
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
    let posts: Vec<(String, u64)> = g
        .notes
        .iter()
        .map(|e| (key(&e.id), e.created_at.as_secs()))
        .collect();
    let times: Vec<u64> = posts.iter().map(|(_, at)| *at).collect();
    let end = end_key(times.last().copied().unwrap_or(0));
    let around = Around {
        posts: &posts,
        end: &end,
        since: times.first().copied().filter(|_| slot.first),
    };
    let gaps = g.gaps.as_deref().unwrap_or_default();
    let rows = rows(&times, gaps, g.has_more == Some(false));
    let at = |ix: usize| {
        let gap = rows.iter().find(|(at, _)| *at == ix).map(|(_, gap)| *gap);
        html! { @if let Some(gap) = gap { (row(slot, gap, false, &around)) } }
    };
    let list = html! {
        @for (ix, ev) in g.notes.iter().enumerate() {
            (at(ix))
            (slot.anchor(&posts[ix].0))
            (card(ev))
        }
        (at(times.len()))
        (slot.anchor(&end))
        @if slot.first && g.gaps.is_none() { (later(slot, &posts)) }
    };
    (list, rows.iter().any(|(ix, _)| *ix == times.len()))
}

fn end_key(oldest: u64) -> String {
    format!("end-{oldest}")
}

/// Asks for what the page was shown too early to know.
fn later(slot: &Slot, posts: &[(String, u64)]) -> Markup {
    let (Some((_, top)), Some((_, bottom))) = (posts.first(), posts.last()) else {
        return html! {};
    };
    let seen: Vec<&str> = posts.iter().map(|(key, _)| key.as_str()).collect();
    let mut url = slot.url("/missing/check");
    url.push_str(&format!("from={bottom}&to={top}&seen={}", seen.join(",")));
    html! { div hidden h-get=(url) h-trigger="load" h-target="this" h-swap="outer" h-push-url="false" {} }
}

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

impl MissingQuery {
    fn feed(&self) -> Feed {
        Feed::from(&HomeQuery {
            r#type: self.r#type.clone(),
            ..Default::default()
        })
    }

    fn place(&self) -> Place {
        self.col.map_or(Place::Home, Place::Column)
    }

    fn seen(&self) -> HashSet<&str> {
        self.seen.split(',').filter(|k| is_key(k)).collect()
    }
}

/// A post's key in an address, as `actions::key` writes it.
fn is_key(key: &str) -> bool {
    key.len() == 16 && key.bytes().all(|b| b.is_ascii_hexdigit())
}

/// GET /missing: the posts in a gap. From its row, they go where they
/// belong on the page; without JavaScript, they're a page of their own.
pub async fn load(
    State(app): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<MissingQuery>,
) -> Response {
    let feed = q.feed();
    let gap = (q.from.min(q.to), q.to);
    let mut g = post::gather_all(app.core.load_gap(gap, feed.kinds()), FILL_READ).await;
    // No verdict: nothing is known that wasn't before.
    let gaps = g.gaps.take().unwrap_or_else(|| vec![gap]);
    let unanswered = gaps.last().is_some_and(|left| left.1 == gap.1);
    post::fill_profiles(&app.core, &mut g).await;
    let mine = Mine::now(&app);
    if !shell::is_fragment_request(&headers) {
        g.gaps = Some(gaps);
        let slot = Slot {
            feed: &feed,
            place: Place::Home,
            first: false,
        };
        let (list, _) = cards(&g, &mine, &slot);
        let body = html! {
            h1 class="visually-hidden" { "Missing posts" }
            @if unanswered {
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
        place: q.place(),
        first: false,
    };
    let next = match q.next.strip_prefix("end-").map(str::parse::<u64>) {
        Some(Ok(at)) => end_key(at),
        _ if is_key(&q.next) => q.next.clone(),
        _ => String::new(),
    };
    let new = |ev: &Event| !q.seen().contains(key(&ev.id).as_str());
    let newest = g
        .notes
        .iter()
        .find(|e| new(e))
        .map(|e| e.created_at.as_secs());
    let since = q.since.filter(|s| gap.0 <= *s);
    // They aren't new posts, so the pill counts from after them.
    let pill = match (since, newest) {
        (Some(since), Some(newest)) if newest > since => {
            out_of_band(home::new_posts(&app, &feed, Some(newest), 0, q.place()))
        }
        _ => html! {},
    };
    let since = since.map(|s| newest.map_or(s, |n| n.max(s)));
    varied(shell::fragment(html! {
        (insert(&g, &gaps, &mine, &slot, &q.seen(), &next, since, unanswered.then_some(gap.1)))
        (pill)
    }))
}

/// GET /missing/check: what the relays said after Home was shown. Rows for
/// what they didn't answer for, and the posts they had that belong between
/// the ones shown. Newer posts are the pill's.
pub async fn check(State(app): State<Shared>, Query(q): Query<MissingQuery>) -> Response {
    let feed = q.feed();
    let rx = app.core.refresh(feed.kinds(), Some(q.from));
    let mut g = post::gather_all(rx, FILL_READ).await;
    let seen = q.seen();
    // `restarted`: so much is new that the page shown isn't in it.
    if g.restarted || seen.is_empty() {
        return shell::fragment(html! {});
    }
    let mut gaps = g.gaps.take().unwrap_or_default();
    gaps.retain_mut(|gap| {
        gap.0 = gap.0.max(q.from);
        gap.0 < gap.1
    });
    g.notes.retain(|e| {
        let at = e.created_at.as_secs();
        // The next page has the rest of the last post's second.
        seen.contains(key(&e.id).as_str()) || (at > q.from && at <= q.to)
    });
    post::fill_profiles(&app.core, &mut g).await;
    let mine = Mine::now(&app);
    let slot = Slot {
        feed: &feed,
        place: q.place(),
        first: false,
    };
    let end = end_key(q.from);
    shell::fragment(insert(
        &g,
        &gaps,
        &mine,
        &slot,
        &seen,
        &end,
        Some(q.to),
        None,
    ))
}

/// The posts in `g` the page doesn't show yet, and its rows, each sent to
/// the anchor of the shown post it goes above. `next` is for those below
/// all of them; `unanswered` is the end of a gap that was just asked about.
#[allow(clippy::too_many_arguments)]
fn insert(
    g: &Gathered,
    gaps: &[Span],
    mine: &Mine,
    slot: &Slot,
    seen: &HashSet<&str>,
    next: &str,
    since: Option<u64>,
    unanswered: Option<u64>,
) -> Markup {
    let posts: Vec<(String, u64)> = g
        .notes
        .iter()
        .map(|e| (key(&e.id), e.created_at.as_secs()))
        .collect();
    let times: Vec<u64> = posts.iter().map(|(_, at)| *at).collect();
    let around = Around {
        posts: &posts,
        end: next,
        since,
    };
    let rows = rows(&times, gaps, false);
    let mut out: Vec<Markup> = Vec::new();
    let mut waiting: Vec<Markup> = Vec::new();
    let mut new: Vec<Event> = Vec::new();
    let mut send = |waiting: &mut Vec<Markup>, to: &str| {
        if !waiting.is_empty() {
            out.push(html! {
                div h-oob="before" id=(slot.anchor_id(to)) { @for m in waiting.drain(..) { (m) } }
            });
        }
    };
    for ix in 0..=posts.len() {
        if let Some((_, gap)) = rows.iter().find(|(at, _)| *at == ix) {
            waiting.push(row(slot, *gap, unanswered == Some(gap.1), &around));
        }
        let Some((key, _)) = posts.get(ix) else {
            break;
        };
        if seen.contains(key.as_str()) {
            send(&mut waiting, key);
            continue;
        }
        let ev = &g.notes[ix];
        waiting.push(html! {
            (slot.anchor(key))
            (post::card(ev, &g.profiles, post::Place::Feed, Some(mine)))
        });
        new.push(ev.clone());
    }
    send(&mut waiting, next);
    html! {
        @for m in &out { (m) }
        (post::counts_loader(&new))
    }
}

/// A piece that replaces the one with its id, wherever the answer goes.
fn out_of_band(piece: Markup) -> Markup {
    PreEscaped(
        piece
            .into_string()
            .replacen("<div ", "<div h-oob=\"outer\" ", 1),
    )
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
        let early = cards(&page(&notes, None), &Mine::empty(), &slot).0;
        assert!(early.into_string().contains("/missing/check?col=2&amp;"));
    }

    #[test]
    fn a_row_above_the_newest_post_covers_all_since_it() {
        let feed = Feed::follows();
        let slot = Slot {
            feed: &feed,
            place: Place::Home,
            first: true,
        };
        let newest = note(90);
        let g = page(std::slice::from_ref(&newest), Some(vec![(120, 200)]));
        let html = cards(&g, &Mine::empty(), &slot).0.into_string();
        let link = format!(
            "from=90&amp;to=200&amp;next=end-90&amp;seen={}&amp;since=90",
            key(&newest.id)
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
        };
        let (html, _) = cards(&page(&[note(90)], None), &Mine::empty(), &slot);
        let html = html.into_string();
        assert!(!html.contains("/missing"), "{html}");
        assert!(!html.contains("id=\"before-"), "{html}");
    }

    #[test]
    fn late_posts_go_between_the_ones_shown() {
        let (a, late, b, last) = (note(90), note(70), note(60), note(50));
        let g = page(&[a.clone(), late.clone(), b.clone(), last.clone()], None);
        let feed = Feed::follows();
        let slot = Slot {
            feed: &feed,
            place: Place::Home,
            first: false,
        };
        let (ka, kb) = (key(&a.id), key(&b.id));
        let seen: HashSet<&str> = [ka.as_str(), kb.as_str()].into();
        let html = insert(
            &g,
            &[(10, 45)],
            &Mine::empty(),
            &slot,
            &seen,
            "end-9",
            None,
            Some(45),
        )
        .into_string();
        // What's shown isn't sent again.
        assert!(!html.contains("written at 90") && !html.contains("written at 60"));
        in_order(
            &html,
            &[
                format!("<div h-oob=\"before\" id=\"before-{kb}\">"),
                "written at 70".into(),
                "<div h-oob=\"before\" id=\"before-end-9\">".into(),
                "written at 50".into(),
                "The relays didn't answer.".into(),
                "Try again".into(),
            ],
        );
    }

    #[test]
    fn an_address_names_only_posts() {
        assert!(is_key("0123456789abcdef"));
        for bad in ["", "0123", "0123456789abcdeg", "\"><script>aaaaaa"] {
            assert!(!is_key(bad), "{bad}");
        }
    }
}
