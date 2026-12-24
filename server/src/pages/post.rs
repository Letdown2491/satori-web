//! A post as feeds and threads show it (design.md, Posts): avatar, name,
//! time, then the words. The buttons under posts come with #8.

use std::collections::{HashMap, HashSet};

use maud::{Markup, html};
use nostr::prelude::*;
use std::time::Duration;

use satori_core::manager::{FeedEvent, FeedRx, Profile};
use tokio::time::Instant;

use crate::pages::actions::{self, Mine};
use crate::pages::{gaps, post_menu};
use crate::render;

/// What a feed or thread gathered: posts and the profiles to name them.
#[derive(Default, Clone)]
pub struct Gathered {
    pub notes: Vec<Event>,
    pub profiles: HashMap<PublicKey, Profile>,
    pub failed: Option<String>,
    /// An older page's answer: whether history goes on past it.
    pub has_more: Option<bool>,
    /// A thread's earlier posts, root first, and whether the walk stopped
    /// at a post no relay had.
    pub ancestors: Vec<Event>,
    pub ancestors_cut: bool,
    /// The read finished, rather than the page running out of time.
    pub complete: bool,
    /// The parts of this page's period no relay answered for, oldest
    /// first. None until the core has said (`pages::gaps`).
    pub gaps: Option<Vec<satori_core::checked::Span>>,
    /// How far back that verdict goes.
    pub looked_from: u64,
    /// The core started again from the newest posts (`FeedEvent::Restart`).
    pub restarted: bool,
}

/// Where a post is shown, which decides its details (design.md, Posts).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// In a feed: "Replying to" above it, long posts folded.
    Feed,
    /// In a thread, not opened: its place in the list says what it
    /// answers, so no "Replying to" line.
    Thread,
    /// The thread's opened post: in full, larger, with the full time.
    Opened,
    /// Quoted inside another post: compact, no buttons, no quotes of its
    /// own.
    Embed,
}

impl Place {
    /// The place as a menu link carries it, so a pick redraws the post
    /// the way it was shown.
    pub fn as_str(self) -> &'static str {
        match self {
            Place::Feed => "feed",
            Place::Thread => "thread",
            Place::Opened => "opened",
            Place::Embed => "embed",
        }
    }

    pub fn parse(s: &str) -> Place {
        match s {
            "feed" => Place::Feed,
            "opened" => Place::Opened,
            "embed" => Place::Embed,
            _ => Place::Thread,
        }
    }
}

/// A post. With `mine` it carries its buttons and, on your own posts, the
/// ⋮ menu; without, it's a quiet preview (the composer's context).
pub fn card(
    ev: &Event,
    profiles: &HashMap<PublicKey, Profile>,
    place: Place,
    mine: Option<&Mine>,
) -> Markup {
    // A repost shows the post it carries, once its signature checks out.
    let (shown, reposter) = match repost_inner(ev) {
        Some(inner) => (inner, Some(ev.pubkey)),
        None if is_repost(ev.kind) => return repost_missing(ev, profiles),
        None => (ev.clone(), None),
    };
    let author = shown.pubkey;
    let link = format!("/e/{}", note_id(&shown.id));
    let profile_link = format!("/p/{}", render::npub(&author));
    let opened = place == Place::Opened;
    // What the core's filter holds back (muted words, hashtags, threads,
    // spam signals), on the surfaces that carry buttons; a preview shows
    // what the reader asked for.
    let held = mine
        .and_then(|_| satori_core::filter::judge(&shown))
        .map(|r| r.label());
    let inner = crate::cards::body(&shown, profiles, place);
    // NIP-36: a warned post, of any kind, stays behind its reason until
    // shown.
    let content = match satori_core::nip::fields::content_warning(&shown) {
        Some(reason) => html! {
            details class="veil" {
                summary {
                    span { @if reason.is_empty() { "Sensitive content" } @else { "Sensitive: " (reason) } }
                    span class="veil-show" { "Show" }
                }
                (inner)
            }
        },
        None => inner,
    };
    let body = html! {
        (content)
        @if let Some(m) = mine {
            (post_menu::engagement_toggle(&shown))
            (actions::bar(&shown, m))
            (post_menu::engagement_slot(&shown))
        }
    };
    let verified = satori_core::nip05::verified(
        &author,
        profiles
            .get(&author)
            .map(|p| p.nip05.as_str())
            .unwrap_or(""),
    );
    html! {
        // Right-click anywhere on the post opens its menu (design.md,
        // Posts: Header); Shift+right-click keeps the browser's.
        article class={ "post" @if opened { " opened" } } id=(actions::post_dom_id(&shown.id))
            h-contextmenu=[mine.map(|_| post_menu::context_id(&shown))] {
            div class="body" {
                @if let Some(r) = reposter {
                    p class="context reposted" { a href={ "/p/" (render::npub(&r)) } { (render::name(&r, profiles)) } " reposted" }
                }
                // Desktop's header: a small avatar inline with the name,
                // the time on the right. The text starts at the post's edge.
                header {
                    a class="who" href=(profile_link) aria-hidden="true" tabindex="-1" {
                        (render::avatar(Some(&author), profiles.get(&author), "inline"))
                    }
                    a class="name" href=(profile_link) { (render::name(&author, profiles)) }
                    @if verified {
                        span class="verified" role="img" aria-label="Verified" title="Verified" {
                            svg class="icon" viewBox="0 0 24 24" aria-hidden="true" { path d="M20 6 9 17l-5-5" {} }
                        }
                    }
                    @if opened {
                        span class="time" { (render::full_time(shown.created_at)) }
                    } @else {
                        a class="time" href=(link) title=(render::full_time(shown.created_at)) { (render::age(shown.created_at)) }
                    }
                    @if mine.is_some() { (post_menu::trigger(&shown, place)) }
                }
                // Under the name, lined up with it (design.md, Reply context).
                @if place == Place::Feed {
                    (replying_to(&shown, profiles))
                }
                @if matches!(place, Place::Feed | Place::Opened) {
                    (crate::cards::comment_context(&shown))
                }
                @if let Some(reason) = &held {
                    // Held by a mute or a spam signal: the reason, and the
                    // post behind Show (design.md, D110).
                    details class="veil" {
                        summary { span { "Hidden: " (reason) } span class="veil-show" { "Show" } }
                        (body)
                    }
                } @else {
                    (body)
                }
            }
        }
    }
}

/// "Replying to Alice and 2 others" (design.md, Reply context): the names
/// open profiles, the line opens the parent.
fn replying_to(ev: &Event, profiles: &HashMap<PublicKey, Profile>) -> Markup {
    // Replies are a kind-1 concern (desktop's reply_context): other kinds'
    // `e` tags are references, such as an attestation's subject (#40).
    if ev.kind != Kind::TextNote {
        return html! {};
    }
    let Some((parent, _)) = satori_core::nip::nip10::reply_parent(ev) else {
        return html! {};
    };
    let mut people: Vec<PublicKey> = Vec::new();
    for pk in ev.tags.public_keys() {
        if pk != ev.pubkey && !people.contains(&pk) {
            people.push(pk);
        }
    }
    let parent_link = match EventId::parse(&parent) {
        Ok(id) => format!("/e/{}", note_id(&id)),
        Err(_) => return html! {},
    };
    html! {
        p class="context" {
            a href=(parent_link) { "Replying to" }
            @if let Some(first) = people.first() {
                " " a href={ "/p/" (render::npub(first)) } { (render::name(first, profiles)) }
                @match people.len() - 1 {
                    0 => {},
                    1 => { " and 1 other" },
                    n => { " and " (n) " others" },
                }
            } @else {
                " a post"
            }
        }
    }
}

/// A feed's posts, then what comes after them: the next page, which loads
/// by itself as it nears the screen (a plain link without JavaScript), or
/// the ensō at the end of history. `older` makes the next page's address.
///
/// `slot` is for a feed whose gaps show as rows (`pages::gaps`).
pub fn list(
    g: &Gathered,
    mine: &Mine,
    slot: Option<&gaps::Slot>,
    older: impl Fn(u64) -> String,
) -> Markup {
    let oldest = g.notes.last().map(|e| e.created_at.as_secs());
    let next = oldest.map(|until| {
        // `until` includes its own second, so the posts this page ends on
        // come again; the next page leaves them out.
        let seen: Vec<String> = g
            .notes
            .iter()
            .filter(|e| e.created_at.as_secs() == until)
            .map(|e| actions::key(&e.id))
            .collect();
        format!("{}&seen={}", older(until), seen.join(","))
    });
    let (cards, ends_in_gap) = match slot {
        Some(slot) => gaps::cards(g, mine, slot),
        None => (
            html! { @for ev in &g.notes { (card(ev, &g.profiles, Place::Feed, Some(mine))) } },
            false,
        ),
    };
    html! {
        (cards)
        (counts_loader(&g.notes))
        @match (g.has_more, next) {
            (Some(false), _) | (_, None) => { @if !ends_in_gap { (caught_up()) } }
            (_, Some(next)) => {
                // It replaces itself (`this`), so two feeds on one page,
                // as columns are, each page down on their own.
                div class="more" h-get=(next) h-trigger="intersect once root-margin:800px" h-target="this" h-swap="outer" {
                    a href=(next) { "Older posts" }
                }
            }
        }
    }
}

/// Leave out the posts the previous page already showed (`list`'s `seen`).
pub fn drop_seen(g: &mut Gathered, seen: Option<&str>) {
    let Some(seen) = seen.filter(|s| !s.is_empty()) else {
        return;
    };
    let seen: Vec<&str> = seen.split(',').filter(|s| actions::is_key(s)).collect();
    g.notes
        .retain(|e| !seen.contains(&actions::key(&e.id).as_str()));
}

pub fn caught_up() -> Markup {
    html! {
        div class="caught-up" {
            (render::enso(56))
            p { "Caught up." }
        }
    }
}

pub fn note_id(id: &EventId) -> String {
    id.to_bech32().unwrap_or_else(|_| id.to_hex())
}

/// Everyone a page's posts name: authors, reposters and the people
/// replied to, for one profile fetch.
pub fn people(notes: &[Event]) -> Vec<PublicKey> {
    let mut out: Vec<PublicKey> = Vec::new();
    for ev in notes {
        out.push(ev.pubkey);
        out.extend(ev.tags.public_keys().take(4));
        if let Some(inner) = repost_inner(ev) {
            out.push(inner.pubkey);
        }
    }
    out.sort();
    out.dedup();
    out
}

/// How long a page waits on a read that answers all at once, after the
/// core's relay read (4 s, `READ_BUDGET`) has had its time.
pub const RELAY_READ: Duration = Duration::from_secs(6);

/// After the first posts arrive, how long to wait for more before showing
/// the page. The store answers first, at once; relays after.
const GRACE: Duration = Duration::from_millis(350);

/// Read a feed channel until it's done, or until a short grace after the
/// first posts, or until the deadline when none come.
pub async fn gather(rx: FeedRx, deadline: Duration) -> Gathered {
    let mut reading = Reading::new(rx);
    reading.first(deadline).await;
    reading.page()
}

/// Read a feed channel to its last word, or until the deadline.
pub async fn gather_all(rx: FeedRx, deadline: Duration) -> Gathered {
    let mut reading = Reading::new(rx);
    reading.on(deadline).await;
    reading.page()
}

/// A feed channel and what it has sent so far. A page shows what came
/// first, and a later request can read on from there.
pub struct Reading {
    rx: FeedRx,
    notes: HashMap<EventId, Event>,
    g: Gathered,
}

impl Reading {
    pub fn new(rx: FeedRx) -> Self {
        Self {
            rx,
            notes: HashMap::new(),
            g: Gathered::default(),
        }
    }

    /// Read enough to show: until a short grace after the first posts, or
    /// the deadline.
    pub async fn first(&mut self, deadline: Duration) {
        self.read(deadline, Some(GRACE)).await;
    }

    /// Read on, until the core has said everything or `wait` is over.
    pub async fn on(&mut self, wait: Duration) {
        self.read(wait, None).await;
    }

    /// The core has said everything about this page's period.
    pub fn done(&self) -> bool {
        self.g.complete || self.g.gaps.is_some() || self.g.failed.is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.notes.is_empty()
    }

    /// The date of the last post it has.
    pub fn oldest(&self) -> Option<u64> {
        self.notes.values().map(|e| e.created_at.as_secs()).min()
    }

    /// The core's verdict goes back to `shown`, the last post on a page. A
    /// feed that has none has nothing more to say.
    pub fn covers(&self, shown: Option<u64>) -> bool {
        self.g.gaps.is_none() || shown.is_none_or(|at| self.g.looked_from <= at)
    }

    /// What has come so far, newest first. Posts of one second keep one
    /// order, whichever request draws them.
    pub fn page(&self) -> Gathered {
        let mut g = self.g.clone();
        g.notes = self.notes.values().cloned().collect();
        g.notes
            .sort_by_key(|e| (std::cmp::Reverse(e.created_at), e.id));
        g
    }

    async fn read(&mut self, deadline: Duration, grace: Option<Duration>) {
        let (notes, g) = (&mut self.notes, &mut self.g);
        let mut until = Instant::now() + deadline;
        loop {
            let ev = match tokio::time::timeout_at(until, self.rx.recv()).await {
                Ok(Some(ev)) => ev,
                Ok(None) => {
                    g.complete = true;
                    break;
                }
                Err(_) => break,
            };
            match ev {
                FeedEvent::Loaded(p) => add(notes, g, p.notes, p.profiles),
                FeedEvent::Restart(p) => {
                    // More arrived than one load shows: start again from the newest.
                    notes.clear();
                    g.restarted = true;
                    add(notes, g, p.notes, p.profiles);
                }
                FeedEvent::Older(p, more) => {
                    add(notes, g, p.notes, p.profiles);
                    g.has_more = Some(more);
                    g.complete = true;
                    // Its gaps come right after it, from a feed that has any.
                }
                FeedEvent::Gaps { looked, gaps } => {
                    g.looked_from = looked.0;
                    g.gaps = Some(gaps);
                    // The last word on a period.
                    if grace.is_none() {
                        break;
                    }
                }
                FeedEvent::Replies(es, ps) | FeedEvent::Comments(es, ps) => add(notes, g, es, ps),
                FeedEvent::Ancestors(es, ps, cut) => {
                    g.ancestors = es;
                    g.ancestors_cut = cut;
                    g.profiles.extend(ps.into_iter().map(|p| (p.pubkey, p)));
                }
                FeedEvent::Profiles(ps) => g.profiles.extend(ps.into_iter().map(|p| (p.pubkey, p))),
                FeedEvent::Failed(e) => g.failed = Some(e),
                _ => {}
            }
            if let Some(grace) = grace
                && (!notes.is_empty() || !g.ancestors.is_empty() || g.has_more.is_some())
            {
                until = until.min(Instant::now() + grace);
            }
        }
    }
}

fn add(notes: &mut HashMap<EventId, Event>, g: &mut Gathered, es: Vec<Event>, ps: Vec<Profile>) {
    notes.extend(es.into_iter().map(|e| (e.id, e)));
    g.profiles.extend(ps.into_iter().map(|p| (p.pubkey, p)));
}

/// Fetch the profiles a page names that it doesn't have yet.
pub async fn fill_profiles(core: &std::sync::Arc<satori_core::manager::Core>, g: &mut Gathered) {
    fill_reposts(core, g).await;
    let mut all = g.notes.clone();
    all.extend(g.ancestors.iter().cloned());
    // The profiles the core already holds first; the relays for the rest.
    let mut missing: Vec<PublicKey> = Vec::new();
    for pk in people(&all) {
        if g.profiles.contains_key(&pk) {
            continue;
        }
        match core.profile_of(&pk) {
            Some(p) => {
                g.profiles.insert(pk, p);
            }
            None => missing.push(pk),
        }
    }
    if missing.is_empty() {
        return;
    }
    let mut rx = core.ensure_profiles(missing);
    let stop = Instant::now() + Duration::from_millis(1200);
    while let Ok(Some(ev)) = tokio::time::timeout_at(stop, rx.recv()).await {
        if let FeedEvent::Profiles(ps) = ev {
            g.profiles.extend(ps.into_iter().map(|p| (p.pubkey, p)));
        }
    }
}

/// A repost (kind 6) or a repost of another kind (kind 16, NIP-18).
pub fn is_repost(kind: Kind) -> bool {
    matches!(kind, Kind::Repost | Kind::GenericRepost)
}

/// The post a repost carries in its content, when its signature checks
/// out: otherwise anyone could "repost" a post its named author never
/// wrote.
pub fn repost_inner(ev: &Event) -> Option<Event> {
    if !is_repost(ev.kind) {
        return None;
    }
    Event::from_json(&ev.content)
        .ok()
        .filter(|inner| inner.verify().is_ok())
}

/// How long a page waits for the posts its reposts name.
const REPOSTED_WAIT: Duration = Duration::from_millis(1500);

/// NIP-18 lets a repost leave its post out and only name it in an `e`
/// tag. Fetch those posts, from the store or the relays, and put each in
/// its repost's content, where a repost may carry it, so the card shows
/// it like any other. Its own signature is still checked when it shows.
/// A repost whose post can't be found leaves the list, as desktop's does:
/// "Bob reposted" over nothing says nothing.
async fn fill_reposts(core: &std::sync::Arc<satori_core::manager::Core>, g: &mut Gathered) {
    let named: Vec<(usize, EventId)> = g
        .notes
        .iter()
        .enumerate()
        .filter(|(_, ev)| is_repost(ev.kind) && repost_inner(ev).is_none())
        .filter_map(|(i, ev)| Some((i, ev.tags.event_ids().next()?)))
        .collect();
    if !g
        .notes
        .iter()
        .any(|ev| is_repost(ev.kind) && repost_inner(ev).is_none())
    {
        one_card_per_post(&mut g.notes);
        return;
    }
    // Every request starts at once; then each is read against one deadline.
    let asks: Vec<_> = named
        .iter()
        .map(|(i, id)| (*i, *id, core.note_by_id(*id)))
        .collect();
    let stop = Instant::now() + REPOSTED_WAIT;
    for (i, id, mut rx) in asks {
        let found = tokio::time::timeout_at(stop, rx.recv())
            .await
            .ok()
            .flatten()
            .flatten()
            .filter(|post| post.id == id && post.verify().is_ok());
        if let Some(post) = found {
            g.notes[i].content = post.as_json();
        }
    }
    g.notes
        .retain(|ev| !is_repost(ev.kind) || repost_inner(ev).is_some());
    one_card_per_post(&mut g.notes);
}

/// One card per post: when a page holds a post and reposts of it, or
/// several reposts of one post, the post itself stays, else its newest
/// repost.
fn one_card_per_post(notes: &mut Vec<Event>) {
    let originals: HashSet<EventId> = notes
        .iter()
        .filter(|ev| !is_repost(ev.kind))
        .map(|ev| ev.id)
        .collect();
    let mut newest: HashMap<EventId, (Timestamp, EventId)> = HashMap::new();
    for ev in notes.iter() {
        if let Some(inner) = repost_inner(ev) {
            let best = newest.entry(inner.id).or_insert((ev.created_at, ev.id));
            if ev.created_at > best.0 {
                *best = (ev.created_at, ev.id);
            }
        }
    }
    notes.retain(|ev| match repost_inner(ev) {
        Some(inner) => {
            !originals.contains(&inner.id) && newest.get(&inner.id).map(|b| b.1) == Some(ev.id)
        }
        None => true,
    });
}

/// A repost whose post isn't at hand, on a page that didn't fetch it: a
/// quiet line, never "can't show kind 6".
fn repost_missing(ev: &Event, profiles: &HashMap<PublicKey, Profile>) -> Markup {
    let link = ev
        .tags
        .event_ids()
        .next()
        .map(|id| format!("/e/{}", note_id(&id)));
    html! {
        article class="post repost-missing" id=(actions::post_dom_id(&ev.id)) {
            p class="context" {
                a href={ "/p/" (render::npub(&ev.pubkey)) } { (render::name(&ev.pubkey, profiles)) }
                " reposted "
                @match link {
                    Some(l) => { a href=(l) { "a post" } " Satori couldn't find." }
                    None => "a post Satori couldn't find.",
                }
            }
        }
    }
}

/// A post id from a link: `nevent`, `note` or hex.
pub fn parse_event_id(s: &str) -> Option<EventId> {
    if let Ok(n) = Nip19Event::from_bech32(s) {
        return Some(n.event_id);
    }
    EventId::parse(s).ok()
}

/// The most posts one counts request asks about.
const COUNTS_MAX: usize = 60;
/// How long the counts wait for the relays.
const COUNTS_WAIT: Duration = Duration::from_secs(8);

/// The id a card shows: a repost's post, or the post itself.
pub fn shown_id(ev: &Event) -> EventId {
    repost_inner(ev).map_or(ev.id, |inner| inner.id)
}

/// Asks for the page's reply counts once it has loaded, so the page
/// doesn't wait on them. Without JavaScript the counts don't show.
pub fn counts_loader(notes: &[Event]) -> Markup {
    let ids: Vec<String> = notes
        .iter()
        .take(COUNTS_MAX)
        .map(|e| shown_id(e).to_hex())
        .collect();
    if ids.is_empty() {
        return html! {};
    }
    let url = format!("/counts?ids={}", ids.join(","));
    html! { div hidden h-get=(url) h-trigger="load" h-target="this" h-swap="outer" h-push-url="false" {} }
}

#[derive(serde::Deserialize)]
pub struct CountsQuery {
    #[serde(default)]
    ids: String,
}

/// GET /counts: each post's reply count, swapped in beside its reply
/// button (only counts above zero show).
pub async fn counts(
    axum::extract::State(app): axum::extract::State<crate::state::Shared>,
    axum::extract::Query(q): axum::extract::Query<CountsQuery>,
) -> axum::response::Response {
    let ids: Vec<EventId> = q
        .ids
        .split(',')
        .filter_map(|h| EventId::from_hex(h).ok())
        .take(COUNTS_MAX)
        .collect();
    // The page's posts are in the store, so these are quick.
    let mut notes: Vec<Event> = Vec::with_capacity(ids.len());
    for id in &ids {
        if let Some(ev) = crate::pages::compose::find(&app, Some(&id.to_hex())).await {
            notes.push(ev);
        }
    }
    let targets = notes
        .iter()
        .map(|n| (n.id, satori_core::nip::comment::CommentTarget::for_event(n)))
        .collect();
    let mut rx = app.core.comment_counts(targets);
    let counts = match tokio::time::timeout(COUNTS_WAIT, rx.recv()).await {
        Ok(Some(FeedEvent::CommentCounts(c))) => c,
        _ => Vec::new(),
    };
    crate::shell::fragment(html! {
        @for (id, n) in counts.iter().filter(|(_, n)| *n > 0) {
            span h-oob="outer" class="count" id={ "rc-" (&id.to_hex()[..16]) } { (n) }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(keys: &Keys, at: u64, text: &str) -> Event {
        keys.sign_event(UnsignedEvent::new(
            keys.public_key(),
            Timestamp::from(at),
            Kind::TextNote,
            vec![],
            text,
        ))
        .unwrap()
    }

    /// A repost carries its post when the post's signature checks out,
    /// in kind 6 or 16, and only then.
    #[test]
    fn a_repost_carries_a_signed_post() {
        let keys = Keys::generate();
        let post = note(&keys, 10, "the post");
        let repost = |kind: Kind, content: String| {
            keys.sign_event(UnsignedEvent::new(
                keys.public_key(),
                Timestamp::from(20),
                kind,
                vec![],
                content,
            ))
            .unwrap()
        };
        assert_eq!(
            repost_inner(&repost(Kind::Repost, post.as_json())).map(|p| p.id),
            Some(post.id)
        );
        assert_eq!(
            repost_inner(&repost(Kind::GenericRepost, post.as_json())).map(|p| p.id),
            Some(post.id)
        );
        assert!(repost_inner(&repost(Kind::Repost, String::new())).is_none());
        let forged = post.as_json().replace("the post", "not what they wrote");
        assert!(repost_inner(&repost(Kind::Repost, forged)).is_none());
        assert!(repost_inner(&post).is_none());
    }

    /// A post and its reposts make one card: the post, else the newest
    /// repost.
    #[test]
    fn one_card_per_post_keeps_the_post_or_its_newest_repost() {
        let alice = Keys::generate();
        let bob = Keys::generate();
        let post = note(&alice, 10, "the post");
        let repost = |at: u64| {
            bob.sign_event(UnsignedEvent::new(
                bob.public_key(),
                Timestamp::from(at),
                Kind::Repost,
                vec![],
                post.as_json(),
            ))
            .unwrap()
        };
        let (older, newer) = (repost(20), repost(30));
        let mut reposts_only = vec![older.clone(), newer.clone()];
        one_card_per_post(&mut reposts_only);
        assert_eq!(
            reposts_only.iter().map(|e| e.id).collect::<Vec<_>>(),
            vec![newer.id]
        );
        let mut with_post = vec![newer, post.clone(), older];
        one_card_per_post(&mut with_post);
        assert_eq!(
            with_post.iter().map(|e| e.id).collect::<Vec<_>>(),
            vec![post.id]
        );
    }

    /// The next page starts at the last page's oldest second, which it
    /// includes: the posts already shown from that second are left out,
    /// and a different post from the same second is kept.
    #[test]
    fn the_next_page_leaves_out_what_this_one_showed() {
        let keys = Keys::generate();
        let shown = vec![note(&keys, 200, "newer"), note(&keys, 100, "boundary")];
        let page = Gathered {
            notes: shown.clone(),
            has_more: Some(true),
            ..Default::default()
        };
        let html = list(&page, &Mine::empty(), None, |u| format!("/?until={u}")).into_string();
        // The next page's address is on the sentinel after the posts.
        let next = html
            .split("class=\"more\"")
            .nth(1)
            .unwrap()
            .split("h-get=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .replace("&amp;", "&");
        assert_eq!(
            next,
            format!("/?until=100&seen={}", actions::key(&shown[1].id))
        );

        let same_second = note(&keys, 100, "another post that second");
        let mut following = Gathered {
            notes: vec![
                shown[1].clone(),
                same_second.clone(),
                note(&keys, 50, "older"),
            ],
            ..Default::default()
        };
        drop_seen(&mut following, next.split("seen=").nth(1));
        let left: Vec<&str> = following.notes.iter().map(|e| e.content.as_str()).collect();
        assert_eq!(left, ["another post that second", "older"]);
    }

    #[test]
    fn the_end_of_history_is_the_enso() {
        let keys = Keys::generate();
        let last = Gathered {
            notes: vec![note(&keys, 10, "first ever")],
            has_more: Some(false),
            ..Default::default()
        };
        let html = list(&last, &Mine::empty(), None, |u| format!("/?until={u}")).into_string();
        assert!(
            html.contains("Caught up.") && !html.contains("id=\"more\""),
            "{html}"
        );
    }

    /// The core says where posts may be missing right after the page they
    /// belong to, and an older page's ending used to be read before that.
    #[tokio::test(start_paused = true)]
    async fn a_page_is_read_to_its_gaps() {
        let post = note(&Keys::generate(), 10, "the post");
        let page = || satori_core::manager::FeedPage {
            notes: vec![post.clone()],
            profiles: vec![],
        };
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        // Older pages may take longer than the core's reads do.
        tokio::spawn({
            let page = page();
            async move {
                tokio::time::sleep(Duration::from_secs(14)).await;
                tx.send(FeedEvent::Older(page, false)).ok();
                let (looked, gaps) = ((0, 20), vec![(0, 5)]);
                tx.send(FeedEvent::Gaps { looked, gaps }).ok();
            }
        });
        let g = gather(rx, gaps::FILL_READ).await;
        assert_eq!((g.notes.len(), g.has_more), (1, Some(false)));
        assert_eq!(g.gaps, Some(vec![(0, 5)]));

        // The end is a gap, so it isn't "Caught up."
        let feed = crate::pages::home::Feed::follows();
        let slot = gaps::Slot {
            feed: &feed,
            place: crate::pages::home::Place::Home,
            first: false,
            reading: None,
        };
        let end = |g: &Gathered| {
            list(g, &Mine::empty(), Some(&slot), |u| format!("/?until={u}")).into_string()
        };
        let html = end(&g);
        assert!(html.contains("Load missing posts") && !html.contains("Caught up."));
        let whole = Gathered {
            gaps: Some(vec![]),
            ..g
        };
        assert!(end(&whole).contains("Caught up."));

        // Home's first page doesn't wait for the relays' part.
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send(FeedEvent::Loaded(page())).ok();
        let start = Instant::now();
        let g = gather(rx, Duration::from_secs(4)).await;
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(!g.notes.is_empty() && g.gaps.is_none());
        drop(tx);
    }
}
