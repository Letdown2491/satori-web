//! What the cards ask the server for (#15): a poll's results and votes, an
//! event's RSVP, a zap goal's progress, comments (NIP-22), quoted posts,
//! and addresses of addressable posts (`naddr`).
//!
//! Each answer is the piece of the card it replaces. A vote or an RSVP
//! goes through the signer, so its answer names its own place
//! (`H-Retarget`); without JavaScript each lands back on the post's page.

use crate::render::{self, sentence};
use std::collections::HashMap;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::manager::{FeedEvent, Profile};
use satori_core::nip::comment::{self, CommentTarget};
use satori_core::nip::poll;
use serde::Deserialize;

use crate::cards;
use crate::form::Form;
use crate::pages::actions;
use crate::pages::actions::Mine;
use crate::pages::compose::{self, At, Status};
use crate::pages::post::{self, Place, note_id};
use crate::shell;
use crate::signer::{self, Outcome};
use crate::state::{App, Shared};

/// How long a card's piece waits on relays.
const WAIT: Duration = Duration::from_secs(4);

fn gone() -> Response {
    (
        StatusCode::NOT_FOUND,
        shell::fragment(html! { p class="card-meta" { "Couldn't find this post." } }),
    )
        .into_response()
}

/// A piece placed by its own id, for answers that come back through the
/// signer (whose request's placement is gone by then).
fn placed(m: Markup, target: String) -> Response {
    let mut res = shell::fragment(m);
    let h = res.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&target) {
        h.insert("H-Retarget", v);
    }
    h.insert("H-Reswap", HeaderValue::from_static("outer"));
    res
}

/// Back to the post's page, for a form sent without JavaScript.
fn back_to(ev: &Event) -> Response {
    let to = cards::link(ev);
    shell::whole_page(Redirect::to(&to).into_response(), &to)
}

// --- polls ----------------------------------------------------------------

/// What you picked and how everyone voted, as far as relays answer in time.
async fn poll_state(app: &App, ev: &Event) -> (Vec<String>, Vec<(String, u32)>) {
    let mut mine = app.core.own_ballots(vec![ev.clone()]);
    let mut votes = app.core.poll_votes(ev);
    let mut picked: Vec<String> = Vec::new();
    let mut tally: Vec<(String, u32)> = Vec::new();
    let stop = tokio::time::Instant::now() + WAIT;
    let (mut mine_open, mut votes_open) = (true, true);
    while mine_open || votes_open {
        tokio::select! {
            m = mine.recv(), if mine_open => match m {
                Some(FeedEvent::OwnBallots(b)) => {
                    if let Some((_, p)) = b.into_iter().find(|(id, _)| *id == ev.id) {
                        picked = p;
                    }
                }
                Some(_) => {}
                None => mine_open = false,
            },
            v = votes.recv(), if votes_open => match v {
                Some(FeedEvent::PollVotes(t)) => tally = t,
                Some(_) => {}
                None => votes_open = false,
            },
            _ = tokio::time::sleep_until(stop) => break,
        }
    }
    (picked, tally)
}

/// GET /e/{id}/poll: the ballot, or the results once you've voted or the
/// poll has closed.
pub async fn poll_piece(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(ev) = compose::find(&app, Some(&id)).await else {
        return gone();
    };
    if !shell::is_helm_request(&headers) {
        return back_to(&ev);
    }
    let Some(p) = poll::parse(&ev) else {
        return gone();
    };
    let (picked, tally) = poll_state(&app, &ev).await;
    let closed = p
        .ends_at
        .is_some_and(|end| end < Timestamp::now().as_secs());
    shell::fragment(if closed || !picked.is_empty() {
        cards::results(&ev, &p, &tally, &picked)
    } else {
        cards::ballot(&ev, &p, &picked, false, None)
    })
}

/// POST /e/{id}/vote: cast a ballot (NIP-88; voting again replaces it).
pub async fn vote(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(pairs): Form<Vec<(String, String)>>,
) -> Response {
    let helm = shell::is_helm_request(&headers);
    let Some(ev) = compose::find(&app, Some(&id)).await else {
        return gone();
    };
    let Some(p) = poll::parse(&ev) else {
        return gone();
    };
    let mut chosen: Vec<String> = pairs
        .into_iter()
        .filter(|(k, v)| k == "option" && p.options.iter().any(|(id, _)| id == v))
        .map(|(_, v)| v)
        .collect();
    chosen.dedup();
    if !p.multiple {
        chosen.truncate(1);
    }
    let target = format!("#{}", cards::poll_dom_id(&ev.id));
    if chosen.is_empty() {
        return placed(
            cards::ballot(&ev, &p, &[], false, Some("Choose an answer first.")),
            target,
        );
    }
    let rx = app.core.poll_vote(&ev, chosen.clone());
    let link = note_id(&ev.id);
    let render: signer::Render = Box::new(move |app, outcome| {
        let _ = app;
        if !helm {
            return shell::whole_page(
                Redirect::to(&format!("/e/{link}")).into_response(),
                &format!("/e/{link}"),
            );
        }
        match outcome {
            // The results load in place, with this vote among them.
            Outcome::Done | Outcome::Slow => placed(
                html! {
                    div id=(cards::poll_dom_id(&ev.id)) class="poll" h-get={ "/e/" (link) "/poll" } h-trigger="load" h-target={ "#" (cards::poll_dom_id(&ev.id)) } h-swap="outer" h-push-url="false" {
                        p class="card-meta" { "Your vote is in." }
                    }
                },
                target.clone(),
            ),
            Outcome::Failed(e) => placed(
                cards::ballot(
                    &ev,
                    &p,
                    &chosen,
                    false,
                    Some(&format!("Couldn't vote. {}", sentence(&e))),
                ),
                target.clone(),
            ),
            _ => placed(cards::ballot(&ev, &p, &chosen, false, None), target.clone()),
        }
    });
    signer::publish(&app, rx, render).await
}

// --- events ---------------------------------------------------------------

#[derive(Deserialize)]
pub struct RsvpForm {
    status: String,
}

/// POST /e/{id}/rsvp: Going, Maybe or Can't go (NIP-52).
pub async fn rsvp(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(f): Form<RsvpForm>,
) -> Response {
    let helm = shell::is_helm_request(&headers);
    let Some(ev) = compose::find(&app, Some(&id)).await else {
        return gone();
    };
    let status = match f.status.as_str() {
        s @ ("accepted" | "tentative" | "declined") => s.to_string(),
        _ => return (StatusCode::BAD_REQUEST, "Not an answer.").into_response(),
    };
    let rx = app.core.rsvp(&ev, &status);
    let target = format!("#{}", cards::rsvp_dom_id(&ev.id));
    let render: signer::Render = Box::new(move |app, outcome| {
        if !helm {
            if let Outcome::Failed(e) = &outcome {
                app.flash(crate::state::Flash::Error(format!(
                    "Couldn't answer. {}",
                    sentence(e)
                )));
            }
            return back_to(&ev);
        }
        match outcome {
            Outcome::Failed(e) => placed(
                cards::rsvp(
                    &ev,
                    None,
                    Some(&format!("Couldn't answer. {}", sentence(&e))),
                ),
                target.clone(),
            ),
            _ => placed(cards::rsvp(&ev, Some(&status), None), target.clone()),
        }
    });
    signer::publish(&app, rx, render).await
}

// --- zap goals --------------------------------------------------------------

/// GET /e/{id}/goal: how much a zap goal has raised (NIP-75).
pub async fn goal_piece(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(ev) = compose::find(&app, Some(&id)).await else {
        return gone();
    };
    if !shell::is_helm_request(&headers) {
        return back_to(&ev);
    }
    let mut rx = app.core.goal_progress(&ev);
    let raised = tokio::time::timeout(WAIT, async {
        while let Some(m) = rx.recv().await {
            if let FeedEvent::GoalMsat(gid, msat) = m
                && gid == ev.id
            {
                return Some(msat);
            }
        }
        None
    })
    .await
    .ok()
    .flatten();
    shell::fragment(html! {
        div id={ "goal-" (&ev.id.to_hex()[..12]) } class="goal" {
            (cards::goal_bar(&ev, Some(raised.unwrap_or(0))))
        }
    })
}

// --- quoted posts and addresses ----------------------------------------------

/// A post named by note, nevent or naddr.
async fn resolve(app: &App, id: &str) -> Option<Event> {
    if let Ok(c) = Nip19Coordinate::from_bech32(id) {
        // The naddr's relay hints are asked first: an attestation is
        // often kept only on the relay its link names.
        let mut rx = app.core.event_by_address_hinted(
            u16::from(c.coordinate.kind),
            c.coordinate.public_key,
            c.coordinate.identifier.clone(),
            c.relays.iter().map(|r| r.to_string()).collect(),
        );
        return tokio::time::timeout(WAIT, async {
            while let Some(m) = rx.recv().await {
                if let FeedEvent::One(ev, _) = m {
                    return ev;
                }
            }
            None
        })
        .await
        .ok()
        .flatten();
    }
    compose::find(app, Some(id)).await
}

async fn profiles_for(app: &App, ev: &Event) -> HashMap<PublicKey, Profile> {
    let mut g = post::Gathered {
        notes: vec![ev.clone()],
        ..Default::default()
    };
    post::fill_profiles(&app.core, &mut g).await;
    g.profiles
}

/// GET /embed/{id}: a quoted post, compact, to sit inside another.
pub async fn embed(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let page = if id.starts_with("naddr1") {
        format!("/a/{id}")
    } else {
        format!("/e/{id}")
    };
    if !shell::is_helm_request(&headers) {
        return Redirect::to(&page).into_response();
    }
    let Some(ev) = resolve(&app, &id).await else {
        return shell::fragment(html! {
            div class="quote missing" { a href=(page) { "Quoted post" } span class="card-meta" { " · couldn't be found" } }
        });
    };
    let profiles = profiles_for(&app, &ev).await;
    shell::fragment(html! {
        div class="quote" { (post::card(&ev, &profiles, Place::Embed, None)) }
    })
}

/// GET /a/{naddr}: an addressable post (an article, a wiki page) opens at
/// its current version.
pub async fn address(State(app): State<Shared>, Path(id): Path<String>) -> Response {
    match resolve(&app, &id).await {
        Some(ev) => Redirect::to(&cards::link(&ev)).into_response(),
        None => shell::page(
            &app,
            "Not found",
            shell::Nav::None,
            html! { p class="state" { "Couldn't find this. It may have been deleted, or no relay has it." } },
        ),
    }
}

// --- comments (NIP-22) ------------------------------------------------------

/// Where a comment on this post goes: the root it hangs off, and the
/// comment it answers, if it answers one (an answer shares its root).
fn thread_of(ev: &Event) -> Option<(CommentTarget, Option<Event>)> {
    if ev.kind != Kind::Comment {
        return Some((CommentTarget::for_event(ev), None));
    }
    let refs = comment::parse_refs(ev);
    let target = match refs.root? {
        comment::Ref::Event(id) => CommentTarget::Event {
            id,
            kind: refs.root_kind.unwrap_or(1),
            author: refs.root_author.unwrap_or(ev.pubkey),
        },
        comment::Ref::Address { kind, author, d } => CommentTarget::Address { kind, author, d },
        comment::Ref::Url(_) => return None,
    };
    Some((target, Some(ev.clone())))
}

/// The comments section under a post, and the box to add one. Comments
/// are asked for by their parent (NIP-22's lowercase tags), so a post
/// shows the comments on it, and a comment the answers to it.
pub async fn comments(app: &App, ev: &Event) -> Markup {
    let link = note_id(&ev.id);
    let target = if ev.kind == Kind::Comment {
        CommentTarget::Event {
            id: ev.id,
            kind: 1111,
            author: ev.pubkey,
        }
    } else {
        CommentTarget::for_event(ev)
    };
    let mut g = post::gather(app.core.comments(target), WAIT).await;
    g.notes.retain(|c| c.id != ev.id);
    g.notes.sort_by_key(|e| e.created_at);
    post::fill_profiles(&app.core, &mut g).await;
    let mine = Mine::now(app);
    let (heading, empty, placeholder) = if ev.kind == Kind::Comment {
        ("Answers", "No answers yet.", "Answer this comment")
    } else {
        (
            "Comments",
            "No comments yet. Be the first.",
            "Add a comment",
        )
    };
    html! {
        section id="comments" aria-labelledby="comments-h" {
            h2 id="comments-h" class="settings-group" { (heading) }
            @if let Some(e) = &g.failed {
                div class="notice error" role="alert" {
                    p { "Couldn't load the comments." }
                    p class="detail" { (e) }
                    a class="button" href={ "/e/" (link) } h-get={ "/e/" (link) "/comments" } h-target="#comments" h-swap="outer"
                        h-push-url="false" { "Retry" }
                }
            } @else if g.notes.is_empty() {
                p class="state" { (empty) }
            }
            @for c in &g.notes { (post::card(c, &g.profiles, Place::Thread, Some(&mine))) }
            form id="comment" class="comment-form" method="post" action={ "/e/" (link) "/comment" }
                h-target="#comments" h-swap="outer" {
                label for="comment-text" class="visually-hidden" { (placeholder) }
                textarea id="comment-text" name="content" rows="3" required placeholder=(placeholder) {}
                button type="submit" class="primary" { "Comment" }
            }
        }
    }
}

/// GET /e/{id}/comments: the comments section, as it loads below a post.
pub async fn comments_piece(State(app): State<Shared>, Path(id): Path<String>) -> Response {
    let Some(ev) = compose::find(&app, Some(&id)).await else {
        return gone();
    };
    shell::fragment(comments(&app, &ev).await)
}

#[derive(Deserialize)]
pub struct CommentForm {
    content: String,
}

/// POST /e/{id}/comment: comment on a post, or answer a comment.
pub async fn comment(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(f): Form<CommentForm>,
) -> Response {
    let helm = shell::is_helm_request(&headers);
    let Some(ev) = compose::find(&app, Some(&id)).await else {
        return gone();
    };
    let text = f.content.trim().to_string();
    let Some((target, parent)) = thread_of(&ev).filter(|_| !text.is_empty()) else {
        return back_to(&ev);
    };
    let mentions = compose::mentioned(&text);
    let rx = app.core.comment(text, target, parent, mentions, Vec::new());
    let link = note_id(&ev.id);
    let render: signer::Render = Box::new(move |app, outcome| {
        // Like a post, a comment waits out the undo window first.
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
                    .insert(token, crate::state::Held { rx, sends_at });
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
                Status::Held(..) => {
                    crate::state::Flash::Ok("Commenting. It goes out in a few seconds.".into())
                }
                Status::Failed(e) | Status::Problem(e) => {
                    crate::state::Flash::Error(format!("Couldn't comment. {}", sentence(e)))
                }
                _ => crate::state::Flash::Ok("Commented.".into()),
            });
            return back_to(&ev);
        }
        // The section reloads once the comment has gone out, the toast
        // counts down with its Undo, and the box empties.
        placed(
            html! {
                section id="comments" h-get={ "/e/" (link) "/comments" } h-trigger={ "load delay:" (wait) "s" } h-target="#comments"
                    h-swap="outer" h-push-url="false" {
                    @if wait > 0 { p class="state" { "Your comment is on its way…" } } @else { (render::skeleton("Loading comments…")) }
                }
                (actions::oob(compose::status_at(&status, At::Comment)))
            },
            "#comments".to_string(),
        )
    });
    signer::publish(&app, rx, render).await
}
