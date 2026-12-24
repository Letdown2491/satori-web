//! A thread as one list (design.md, Threads): earlier posts, folded when
//! there are more than two, then the opened post in full, then its
//! replies, which load in place after the page shows, and a reply box
//! pinned to the bottom that answers the opened post.
//!
//! Replies nest to depth 3, each with a rail to its parent; deeper ones
//! fold behind "4 more replies", which opens in place. Held replies (a
//! mute, a spam signal, an author outside your network) sink below the
//! rest at every level, and those from outside your network start
//! collapsed (D114), as desktop's thread does.

use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use serde::Deserialize;
use tokio::time::Instant;

use std::collections::{HashMap, HashSet};

use crate::form::Form;
use crate::pages::actions::{self, Mine};
use crate::pages::compose::{self, At, Status};
use crate::pages::post::{self, Gathered, Place};
use crate::render::{self, sentence};
use crate::shell::{self, Nav};
use crate::signer::{self, Outcome};
use crate::state::{App, Flash, Held, Shared};
use satori_core::manager::Profile;
use satori_core::wot::Verdict;

const DEADLINE: Duration = Duration::from_secs(4);
/// How deep replies nest before the rest fold (design.md, Threads).
const DEPTH: usize = 3;

#[derive(Deserialize)]
pub struct ThreadQuery {
    /// Without JavaScript: wait for the replies and show them in the page.
    #[serde(default)]
    replies: bool,
}

pub async fn page(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<ThreadQuery>,
) -> Response {
    let Some(id) = post::parse_event_id(&id) else {
        return not_found();
    };
    let started = Instant::now();
    // The opened post comes from the store or the indexers; then its
    // earlier posts, one hop at a time.
    let mut by_id = app.core.note_by_id(id);
    let opened = tokio::time::timeout(DEADLINE, by_id.recv())
        .await
        .ok()
        .flatten()
        .flatten();
    let mut g = Gathered::default();
    if let Some(opened) = &opened {
        let left = DEADLINE
            .saturating_sub(started.elapsed())
            .max(Duration::from_millis(800));
        let up = post::gather(app.core.ancestors(opened.clone()), left).await;
        g.ancestors = up.ancestors;
        g.ancestors_cut = up.ancestors_cut;
        g.profiles = up.profiles;
        g.notes.push(opened.clone());
    }
    // A note takes replies; anything else takes comments (NIP-22).
    let comments = opened.as_ref().is_some_and(crate::cards::takes_comments);
    let replies = match &opened {
        Some(o) if q.replies && comments => Some(crate::pages::kinds::comments(&app, o).await),
        Some(_) if q.replies => Some(replies(&app, id).await),
        _ => None,
    };
    post::fill_profiles(&app.core, &mut g).await;

    let earlier = &g.ancestors;
    let link = post::note_id(&id);
    let mine = Mine::now(&app);
    let body = html! {
        h1 class="visually-hidden" { "Thread" }
        div class="thread" {
            @if g.ancestors_cut {
                p class="state quiet" { "Earlier posts couldn't be found. They may have been deleted." }
            }
            @if earlier.len() > 2 {
                details class="earlier" {
                    summary { (earlier.len() - 1) " earlier posts" }
                    @for ev in &earlier[..earlier.len() - 1] { (post::card(ev, &g.profiles, Place::Thread, Some(&mine))) }
                }
                (post::card(&earlier[earlier.len() - 1], &g.profiles, Place::Thread, Some(&mine)))
            } @else {
                @for ev in earlier { (post::card(ev, &g.profiles, Place::Thread, Some(&mine))) }
            }
            @match &opened {
                Some(o) => {
                    div id="opened" { (post::card(o, &g.profiles, Place::Opened, Some(&mine))) }
                    (post::counts_loader(std::slice::from_ref(o)))
                    @match &replies {
                        Some(list) => (list),
                        None => {
                            // Replies load in place, below what's showing.
                            @if comments {
                                section id="comments" h-get={ "/e/" (link) "/comments" } h-trigger="load" h-target="#comments" h-swap="outer" h-push-url="false" {
                                    (render::skeleton("Loading comments…"))
                                    noscript { p class="state" { a href={ "/e/" (link) "?replies=true#comments" } { "Show comments" } } }
                                }
                            } @else {
                                div id="replies" h-get={ "/e/" (link) "/replies" } h-trigger="load" h-target="#replies" h-swap="outer" {
                                    (render::skeleton("Loading replies…"))
                                    noscript { p class="state" { a href={ "/e/" (link) "?replies=true" } { "Show replies" } } }
                                }
                            }
                        }
                    }
                    @if !comments { (reply_box(o, &g.profiles, false)) }
                }
                None => {
                    p class="state" { "Couldn't find this post. It may have been deleted, or no relay has it." }
                }
            }
        }
    };
    shell::page(&app, "Thread", Nav::None, body)
}

/// The replies, oldest first, as helm.js loads them below the opened post.
pub async fn replies_fragment(State(app): State<Shared>, Path(id): Path<String>) -> Response {
    let Some(id) = post::parse_event_id(&id) else {
        return not_found();
    };
    shell::fragment(replies(&app, id).await)
}

async fn replies(app: &App, id: EventId) -> Markup {
    let mut g = post::gather(app.core.thread(id), DEADLINE).await;
    g.notes.retain(|e| e.id != id);
    g.notes.sort_by_key(|e| e.created_at);
    post::fill_profiles(&app.core, &mut g).await;
    let mine = Mine::now(app);
    let collapse_on = satori_core::filter::thread_collapse_on();
    let rows = nest(&g.notes, &|e| {
        satori_core::filter::reply_held(e, collapse_on)
    });
    let outside = |pk: &PublicKey| collapse_on && app.core.verdict(pk) == Verdict::NotInNetwork;
    let list = Rows {
        rows: &rows,
        profiles: &g.profiles,
        mine: &mine,
    };
    html! {
        section id="replies" aria-label="Replies" {
            @if let Some(e) = &g.failed {
                div class="notice error" role="alert" {
                    p { "Couldn't load the replies." }
                    p class="detail" { (e) }
                    a class="button" href={ "/e/" (post::note_id(&id)) "?replies=true" } { "Retry" }
                }
            } @else if g.notes.is_empty() && !g.complete {
                // The relays are slow: don't claim there are none.
                p class="state" {
                    "Replies are still coming in from relays. "
                    a href={ "/e/" (post::note_id(&id)) "?replies=true" }
                        h-get={ "/e/" (post::note_id(&id)) "/replies" } h-target="#replies" h-swap="outer" { "Check again" }
                }
            } @else if g.notes.is_empty() {
                p class="state" { "No replies yet. Be the first." }
            }
            (list.top(&outside))
            (post::counts_loader(&g.notes))
        }
    }
}

/// A reply's parent (NIP-10), when it isn't the reply itself.
fn parent_of(ev: &Event) -> Option<EventId> {
    satori_core::nip::nip10::reply_parent(ev)
        .and_then(|(p, _)| EventId::from_hex(&p).ok())
        .filter(|p| *p != ev.id)
}

/// The replies as a tree, flattened in reading order with their depths
/// (desktop's nest_replies). Held replies sink below the rest among
/// their siblings, each taking its own replies with it.
fn nest(replies: &[Event], held: &dyn Fn(&Event) -> bool) -> Vec<(Event, usize)> {
    let ids: HashSet<EventId> = replies.iter().map(|r| r.id).collect();
    let mut children: HashMap<EventId, Vec<&Event>> = HashMap::new();
    let mut roots: Vec<&Event> = Vec::new();
    for r in replies {
        match parent_of(r).filter(|p| ids.contains(p)) {
            Some(p) => children.entry(p).or_default().push(r),
            None => roots.push(r),
        }
    }
    roots.sort_by_cached_key(|e| held(e));
    for kids in children.values_mut() {
        kids.sort_by_cached_key(|e| held(e));
    }
    fn walk(
        ev: &Event,
        depth: usize,
        children: &HashMap<EventId, Vec<&Event>>,
        out: &mut Vec<(Event, usize)>,
    ) {
        out.push((ev.clone(), depth));
        for kid in children.get(&ev.id).into_iter().flatten() {
            walk(kid, depth + 1, children, out);
        }
    }
    let mut out = Vec::new();
    for root in roots {
        walk(root, 0, &children, &mut out);
    }
    out
}

/// The flattened replies, drawn.
struct Rows<'a> {
    rows: &'a [(Event, usize)],
    profiles: &'a HashMap<PublicKey, Profile>,
    mine: &'a Mine,
}

impl Rows<'_> {
    /// The end of the subtree that starts at `i`: the next row no deeper.
    fn subtree_end(&self, i: usize) -> usize {
        let depth = self.rows[i].1;
        (i + 1..self.rows.len())
            .find(|&j| self.rows[j].1 <= depth)
            .unwrap_or(self.rows.len())
    }

    /// Every reply: a reply from outside your network starts collapsed
    /// with its own replies behind one line.
    fn top(&self, outside: &dyn Fn(&PublicKey) -> bool) -> Markup {
        let mut above = None;
        let mut out = String::new();
        let mut i = 0;
        while i < self.rows.len() {
            let end = self.subtree_end(i);
            if outside(&self.rows[i].0.pubkey) {
                let n = end - i;
                let inner = self.plain(i, end, &mut above);
                out.push_str(
                    &html! {
                        details class="outside" {
                            summary { (n) " from outside your network" }
                            (inner)
                        }
                    }
                    .into_string(),
                );
            } else {
                out.push_str(&self.plain(i, end, &mut above).into_string());
            }
            i = end;
        }
        maud::PreEscaped(out)
    }

    /// Rows `from..to`, with those deeper than [`DEPTH`] folded behind
    /// "N more replies" under the reply they hang from.
    fn plain(&self, from: usize, to: usize, above: &mut Option<EventId>) -> Markup {
        let mut out = String::new();
        let mut i = from;
        while i < to {
            if self.rows[i].1 > DEPTH {
                let end = (i..to).find(|&j| self.rows[j].1 <= DEPTH).unwrap_or(to);
                let n = end - i;
                let mut rows = String::new();
                for j in i..end {
                    rows.push_str(&self.row(j, above).into_string());
                }
                out.push_str(
                    &html! {
                        details class="more-replies" {
                            summary { (n) @if n == 1 { " more reply" } @else { " more replies" } }
                            (maud::PreEscaped(rows))
                        }
                    }
                    .into_string(),
                );
                i = end;
            } else {
                out.push_str(&self.row(i, above).into_string());
                i += 1;
            }
        }
        maud::PreEscaped(out)
    }

    /// One reply, indented to its depth, its rail's top dashed when its
    /// parent isn't the post directly above (design.md, Reply context).
    fn row(&self, i: usize, above: &mut Option<EventId>) -> Markup {
        let (ev, depth) = &self.rows[i];
        let shown_depth = (*depth).min(DEPTH);
        let dashed = *depth > 0 && parent_of(ev) != *above;
        *above = Some(ev.id);
        html! {
            div class={ "reply d" (shown_depth) @if dashed { " dashed" } } {
                (post::card(ev, self.profiles, Place::Thread, Some(self.mine)))
            }
        }
    }
}

/// The reply box pinned to the thread's bottom (design.md, Threads): it
/// always answers the opened post; a reply's own button answers it.
fn reply_box(opened: &Event, profiles: &HashMap<PublicKey, Profile>, oob: bool) -> Markup {
    let link = post::note_id(&opened.id);
    let to = crate::render::name(&opened.pubkey, profiles);
    html! {
        form id="reply-box" class="reply-box" method="post" action={ "/e/" (link) "/reply" } h-oob=[oob.then_some("outer")]
            h-target="#replies" h-swap="outer" {
            label for="reply-text" class="visually-hidden" { "Reply to " (to) }
            textarea id="reply-text" name="content" rows="1" required placeholder={ "Reply to " (to) } {}
            button type="submit" class="primary" { "Reply" }
        }
    }
}

#[derive(Deserialize)]
pub struct ReplyForm {
    content: String,
}

/// POST /e/{id}/reply: answer the opened post from the reply box. Like
/// any post it waits out the undo window; the replies reload once it has
/// gone out.
pub async fn reply(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    Form(f): Form<ReplyForm>,
) -> Response {
    let helm = shell::is_helm_request(&headers);
    let Some(ev) = compose::find(&app, Some(&id)).await else {
        return not_found();
    };
    let link = post::note_id(&ev.id);
    let back = format!("/e/{link}?replies=true");
    let text = f.content.trim().to_string();
    if text.is_empty() {
        return axum::response::Redirect::to(&back).into_response();
    }
    let mentions = compose::mentioned(&text);
    let rx = app
        .core
        .post_note(text, Some(ev.clone()), mentions, None, Vec::new());
    let profiles = HashMap::new();
    let render: signer::Render = Box::new(move |app, outcome| {
        let (status, wait) = match outcome {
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
                (Status::Held(token, hold_secs), hold_secs + 2)
            }
            Outcome::Done => (Status::Posted, 0),
            Outcome::Failed(e) => (Status::Failed(e), 0),
            Outcome::Undone => (Status::Undone, 0),
            _ => (
                Status::Problem("Still sending. It will finish in the background.".into()),
                3,
            ),
        };
        if !helm {
            app.flash(match &status {
                Status::Held(..) => Flash::Ok("Replying. It goes out in a few seconds.".into()),
                Status::Failed(e) | Status::Problem(e) => {
                    Flash::Error(format!("Couldn't reply. {}", sentence(e)))
                }
                _ => Flash::Ok("Replied.".into()),
            });
            return axum::response::Redirect::to(&back).into_response();
        }
        // The replies reload once it has gone out, the toast counts down
        // with its Undo, and the box empties.
        let failed = matches!(status, Status::Failed(_) | Status::Problem(_));
        shell::fragment(html! {
            div id="replies" h-get={ "/e/" (link) "/replies" } h-trigger={ "load delay:" (wait) "s" } h-target="#replies"
                h-swap="outer" h-push-url="false" {
                @if wait > 0 { p class="state" { "Your reply is on its way…" } } @else { (render::skeleton("Loading replies…")) }
            }
            (actions::oob(compose::status_at(&status, At::Reply)))
            @if !failed {
                (reply_box(&ev, &profiles, true))
            }
        })
    });
    signer::publish(&app, rx, render).await
}

fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        shell::bare(
            "Not found",
            html! { p class="state" { "That isn't a link to a post." } },
        ),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(keys: &Keys, text: &str, to: Option<&Event>, at: u64) -> Event {
        let tags = to
            .map(|p| vec![Tag::parse(["e", &p.id.to_hex(), "", "reply"]).unwrap()])
            .unwrap_or_default();
        keys.sign_event(UnsignedEvent::new(
            keys.public_key(),
            Timestamp::from(at),
            Kind::TextNote,
            tags,
            text,
        ))
        .unwrap()
    }

    #[test]
    fn replies_nest_and_held_ones_sink() {
        let k = Keys::generate();
        let a = reply(&k, "a", None, 1);
        let spam = reply(&k, "spam", None, 2);
        let b = reply(&k, "b", None, 3);
        let a1 = reply(&k, "a1", Some(&a), 4);
        let a11 = reply(&k, "a11", Some(&a1), 5);
        let rows = nest(
            &[a.clone(), spam.clone(), b.clone(), a1.clone(), a11.clone()],
            &|e| e.content == "spam",
        );
        let got: Vec<(&str, usize)> = rows.iter().map(|(e, d)| (e.content.as_str(), *d)).collect();
        assert_eq!(
            got,
            [("a", 0), ("a1", 1), ("a11", 2), ("b", 0), ("spam", 0)]
        );
    }
}
