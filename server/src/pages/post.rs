//! A post as feeds and threads show it (design.md, Posts): avatar, name,
//! time, then the words. The buttons under posts come with #8.

use std::collections::HashMap;

use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::manager::Profile;

use crate::render;

/// What a feed or thread gathered: posts and the profiles to name them.
#[derive(Default)]
pub struct Gathered {
    pub notes: Vec<Event>,
    pub profiles: HashMap<PublicKey, Profile>,
    pub failed: Option<String>,
}

pub fn card(ev: &Event, profiles: &HashMap<PublicKey, Profile>, opened: bool) -> Markup {
    // A repost shows the post it carries, once its signature checks out.
    let (shown, reposter) = match ev.kind {
        Kind::Repost => match Event::from_json(&ev.content) {
            Ok(inner) if inner.verify().is_ok() => (inner, Some(ev.pubkey)),
            _ => (ev.clone(), None),
        },
        _ => (ev.clone(), None),
    };
    let author = shown.pubkey;
    let link = format!(
        "/e/{}",
        shown.id.to_bech32().unwrap_or_else(|_| shown.id.to_hex())
    );
    let profile_link = format!("/p/{}", render::npub(&author));
    html! {
        article class={ "post" @if opened { " opened" } } {
            a href=(profile_link) aria-hidden="true" tabindex="-1" {
                (render::avatar(Some(&author), profiles.get(&author), ""))
            }
            div class="body" {
                @if let Some(r) = reposter {
                    p class="context" { a href={ "/p/" (render::npub(&r)) } { (render::name(&r, profiles)) } " reposted" }
                }
                header {
                    a class="name" href=(profile_link) { (render::name(&author, profiles)) }
                    @if opened {
                        span class="time" { (render::full_time(shown.created_at)) }
                    } @else {
                        a class="time" href=(link) title=(render::full_time(shown.created_at)) { (render::age(shown.created_at)) }
                    }
                }
                p class="content" { (shown.content) }
            }
        }
    }
}

/// Read a feed channel until the deadline: the store answers first, the
/// relays after. The page renders what arrived in time.
pub async fn gather(
    mut rx: satori_core::manager::FeedRx,
    deadline: std::time::Duration,
) -> Gathered {
    use satori_core::manager::FeedEvent;
    let mut notes: HashMap<EventId, Event> = HashMap::new();
    let mut g = Gathered::default();
    let stop = tokio::time::sleep(deadline);
    tokio::pin!(stop);
    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
                Some(FeedEvent::Loaded(p)) | Some(FeedEvent::Restart(p)) => {
                    notes.extend(p.notes.into_iter().map(|e| (e.id, e)));
                    g.profiles.extend(p.profiles.into_iter().map(|pr| (pr.pubkey, pr)));
                }
                Some(FeedEvent::Replies(es, ps)) => {
                    notes.extend(es.into_iter().map(|e| (e.id, e)));
                    g.profiles.extend(ps.into_iter().map(|pr| (pr.pubkey, pr)));
                }
                Some(FeedEvent::Profiles(ps)) => {
                    g.profiles.extend(ps.into_iter().map(|pr| (pr.pubkey, pr)));
                }
                Some(FeedEvent::Failed(e)) => g.failed = Some(e),
                Some(_) => {}
                None => break,
            },
            _ = &mut stop => break,
        }
    }
    g.notes = notes.into_values().collect();
    g.notes.sort_by_key(|e| std::cmp::Reverse(e.created_at));
    g
}

/// A post id from a link: `nevent`, `note` or hex.
pub fn parse_event_id(s: &str) -> Option<EventId> {
    if let Ok(n) = Nip19Event::from_bech32(s) {
        return Some(n.event_id);
    }
    EventId::parse(s).ok()
}
