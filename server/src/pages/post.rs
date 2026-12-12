//! A post as feeds and threads show it (design.md, Posts): avatar, name,
//! time, then the words. The buttons under posts come with #8.

use std::collections::HashMap;

use maud::{Markup, html};
use nostr::prelude::*;
use std::time::Duration;

use satori_core::manager::{FeedEvent, FeedRx, Profile};
use tokio::time::Instant;

use crate::pages::actions::{self, Mine};
use crate::render;

/// What a feed or thread gathered: posts and the profiles to name them.
#[derive(Default)]
pub struct Gathered {
    pub notes: Vec<Event>,
    pub profiles: HashMap<PublicKey, Profile>,
    pub failed: Option<String>,
    /// An older page's answer: whether history goes on past it.
    pub has_more: Option<bool>,
    /// A thread's earlier posts, root first, and whether the walk stopped
    /// at a post no relay had.
    pub ancestors: Vec<Event>,
    pub gap: bool,
    /// The read finished, rather than the page running out of time.
    pub complete: bool,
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
}

/// About 12 lines of a feed's width: longer posts fold behind "Show more".
const LONG_CHARS: usize = 700;
const LONG_LINES: usize = 12;

/// A post. With `mine` it carries its buttons and, on your own posts, the
/// ⋮ menu; without, it's a quiet preview (the composer's context).
pub fn card(
    ev: &Event,
    profiles: &HashMap<PublicKey, Profile>,
    place: Place,
    mine: Option<&Mine>,
) -> Markup {
    // A repost shows the post it carries, once its signature checks out.
    let (shown, reposter) = match ev.kind {
        Kind::Repost => match Event::from_json(&ev.content) {
            Ok(inner) if inner.verify().is_ok() => (inner, Some(ev.pubkey)),
            _ => (ev.clone(), None),
        },
        _ => (ev.clone(), None),
    };
    let author = shown.pubkey;
    let link = format!("/e/{}", note_id(&shown.id));
    let profile_link = format!("/p/{}", render::npub(&author));
    let opened = place == Place::Opened;
    let long = place == Place::Feed
        && (shown.content.chars().count() > LONG_CHARS
            || shown.content.lines().count() > LONG_LINES);
    let fold_id = format!("more-{}", &shown.id.to_hex()[..12]);
    // What the core's filter holds back (muted words, hashtags, threads,
    // spam signals), on the surfaces that carry buttons; a preview shows
    // what the reader asked for.
    let held = mine
        .and_then(|_| satori_core::filter::judge(&shown))
        .map(|r| r.label());
    let assets = crate::media::assets(&shown);
    let hidden = crate::media::hidden_links(&assets);
    let words = render::content_without(&shown.content, profiles, &hidden);
    let body = html! {
        @if long {
            // A checkbox and its label: works without JavaScript.
            div class="fold" {
                input type="checkbox" class="fold-toggle visually-hidden" id=(fold_id);
                div class="content" { (words) }
                label for=(fold_id) class="fold-more" { "Show more" }
            }
        } @else {
            div class="content" { (words) }
        }
        (crate::media::gallery(&assets, &author))
        @if let Some(m) = mine { (actions::bar(&shown, m)) }
    };
    html! {
        article class={ "post" @if opened { " opened" } } id=(actions::post_dom_id(&shown.id)) {
            a href=(profile_link) aria-hidden="true" tabindex="-1" {
                (render::avatar(Some(&author), profiles.get(&author), ""))
            }
            div class="body" {
                @if let Some(r) = reposter {
                    p class="context" { a href={ "/p/" (render::npub(&r)) } { (render::name(&r, profiles)) } " reposted" }
                }
                @if place == Place::Feed {
                    (replying_to(&shown, profiles))
                }
                header {
                    a class="name" href=(profile_link) { (render::name(&author, profiles)) }
                    @if opened {
                        span class="time" { (render::full_time(shown.created_at)) }
                    } @else {
                        a class="time" href=(link) title=(render::full_time(shown.created_at)) { (render::age(shown.created_at)) }
                    }
                    @if let Some(m) = mine { (actions::post_menu(&shown, m)) }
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
pub fn list(g: &Gathered, mine: &Mine, older: impl Fn(u64) -> String) -> Markup {
    let oldest = g.notes.last().map(|e| e.created_at.as_secs());
    let next = oldest.map(|until| {
        // `until` includes its own second, so the posts this page ends on
        // come again; the next page leaves them out.
        let seen: Vec<String> = g
            .notes
            .iter()
            .filter(|e| e.created_at.as_secs() == until)
            .map(|e| e.id.to_hex()[..SEEN_ID].to_string())
            .collect();
        format!("{}&seen={}", older(until), seen.join(","))
    });
    html! {
        @for ev in &g.notes { (card(ev, &g.profiles, Place::Feed, Some(mine))) }
        @match (g.has_more, next) {
            (Some(false), _) | (_, None) => (caught_up()),
            (_, Some(next)) => {
                div id="more" class="more" h-get=(next) h-trigger="intersect once root-margin:800px" h-target="#more" h-swap="outer" {
                    a href=(next) { "Older posts" }
                }
            }
        }
    }
}

/// How much of an id a `seen` list keeps: plenty to tell posts apart.
const SEEN_ID: usize = 16;

/// Leave out the posts the previous page already showed (`list`'s `seen`).
pub fn drop_seen(g: &mut Gathered, seen: Option<&str>) {
    let Some(seen) = seen.filter(|s| !s.is_empty()) else {
        return;
    };
    let seen: Vec<&str> = seen.split(',').filter(|s| s.len() == SEEN_ID).collect();
    g.notes
        .retain(|e| !seen.contains(&&e.id.to_hex()[..SEEN_ID]));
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
        if ev.kind == Kind::Repost
            && let Ok(inner) = Event::from_json(&ev.content)
        {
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
pub async fn gather(mut rx: FeedRx, deadline: Duration) -> Gathered {
    let mut notes: HashMap<EventId, Event> = HashMap::new();
    let mut g = Gathered::default();
    let start = Instant::now();
    let mut until = start + deadline;
    loop {
        let ev = match tokio::time::timeout_at(until, rx.recv()).await {
            Ok(Some(ev)) => ev,
            Ok(None) => {
                g.complete = true;
                break;
            }
            Err(_) => break,
        };
        match ev {
            FeedEvent::Loaded(p) => add(&mut notes, &mut g, p.notes, p.profiles),
            FeedEvent::Restart(p) => {
                // More arrived than one load shows: start again from the newest.
                notes.clear();
                add(&mut notes, &mut g, p.notes, p.profiles);
            }
            FeedEvent::Older(p, more) => {
                add(&mut notes, &mut g, p.notes, p.profiles);
                g.has_more = Some(more);
                g.complete = true;
                break;
            }
            FeedEvent::Replies(es, ps) => add(&mut notes, &mut g, es, ps),
            FeedEvent::Ancestors(es, ps, gap) => {
                g.ancestors = es;
                g.gap = gap;
                g.profiles.extend(ps.into_iter().map(|p| (p.pubkey, p)));
            }
            FeedEvent::Profiles(ps) => g.profiles.extend(ps.into_iter().map(|p| (p.pubkey, p))),
            FeedEvent::Failed(e) => g.failed = Some(e),
            _ => {}
        }
        if !notes.is_empty() || !g.ancestors.is_empty() {
            until = until.min(Instant::now() + GRACE);
        }
    }
    g.notes = notes.into_values().collect();
    g.notes.sort_by_key(|e| std::cmp::Reverse(e.created_at));
    g
}

fn add(notes: &mut HashMap<EventId, Event>, g: &mut Gathered, es: Vec<Event>, ps: Vec<Profile>) {
    notes.extend(es.into_iter().map(|e| (e.id, e)));
    g.profiles.extend(ps.into_iter().map(|p| (p.pubkey, p)));
}

/// Fetch the profiles a page names that it doesn't have yet.
pub async fn fill_profiles(core: &std::sync::Arc<satori_core::manager::Core>, g: &mut Gathered) {
    let mut all = g.notes.clone();
    all.extend(g.ancestors.iter().cloned());
    let missing: Vec<PublicKey> = people(&all)
        .into_iter()
        .filter(|pk| !g.profiles.contains_key(pk))
        .collect();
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

/// A post id from a link: `nevent`, `note` or hex.
pub fn parse_event_id(s: &str) -> Option<EventId> {
    if let Ok(n) = Nip19Event::from_bech32(s) {
        return Some(n.event_id);
    }
    EventId::parse(s).ok()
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
        let html = list(&page, &Mine::empty(), |u| format!("/?until={u}")).into_string();
        // The next page's address is on the sentinel after the posts.
        let next = html
            .split("id=\"more\"")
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
            format!("/?until=100&seen={}", &shown[1].id.to_hex()[..SEEN_ID])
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
        let html = list(&last, &Mine::empty(), |u| format!("/?until={u}")).into_string();
        assert!(
            html.contains("Caught up.") && !html.contains("id=\"more\""),
            "{html}"
        );
    }
}
