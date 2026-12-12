//! A thread as one list (design.md, Threads): earlier posts, folded when
//! there are more than two, then the opened post in full, then its
//! replies, oldest first, which load in place after the page shows.
//! Nesting, folding deep replies and the pinned reply box come with the
//! design pass in 0.10.0.

use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use serde::Deserialize;
use tokio::time::Instant;

use crate::pages::actions::Mine;
use crate::pages::post::{self, Gathered, Place};
use crate::shell::{self, Nav};
use crate::state::{App, Shared};

const DEADLINE: Duration = Duration::from_secs(4);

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
        g.gap = up.gap;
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
            @if g.gap {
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
                    @match &replies {
                        Some(list) => (list),
                        None => {
                            // Replies load in place, below what's showing.
                            @if comments {
                                section id="comments" h-get={ "/e/" (link) "/comments" } h-trigger="load" h-target="#comments" h-swap="outer" h-push-url="false" {
                                    p class="state" { "Loading comments…" }
                                    noscript { p class="state" { a href={ "/e/" (link) "?replies=true#comments" } { "Show comments" } } }
                                }
                            } @else {
                                div id="replies" h-get={ "/e/" (link) "/replies" } h-trigger="load" h-target="#replies" h-swap="outer" {
                                    p class="state" { "Loading replies…" }
                                    noscript { p class="state" { a href={ "/e/" (link) "?replies=true" } { "Show replies" } } }
                                }
                            }
                        }
                    }
                }
                None => {
                    p class="state" { "Couldn't find this post. It may have been deleted, or no relay has it." }
                }
            }
        }
    };
    shell::page(&app, "Post", Nav::None, body)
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
                p class="state" { "No replies yet." }
            }
            @for ev in &g.notes { (post::card(ev, &g.profiles, Place::Thread, Some(&mine))) }
        }
    }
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
