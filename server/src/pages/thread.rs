//! A thread: the opened post and its replies. #5 brings earlier posts and
//! the list order from design.md, Threads.

use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use maud::html;
use nostr::prelude::*;

use crate::pages::post;
use crate::shell::{self, Nav};
use crate::state::Shared;

const DEADLINE: Duration = Duration::from_millis(2500);

pub async fn page(State(app): State<Shared>, Path(id): Path<String>) -> Response {
    let Some(id) = post::parse_event_id(&id) else {
        return (StatusCode::NOT_FOUND, "That isn't a link to a post.").into_response();
    };
    // thread() brings the replies; the post itself comes from the store or
    // the indexers, as desktop's thread view gets it before opening.
    let mut root = app.core.note_by_id(id);
    let (mut g, root) = tokio::join!(post::gather(app.core.thread(id), DEADLINE), async {
        tokio::time::timeout(DEADLINE, root.recv())
            .await
            .ok()
            .flatten()
            .flatten()
    });
    if let Some(root) = root
        && !g.notes.iter().any(|n| n.id == root.id)
    {
        g.notes.push(root);
    }
    let missing: Vec<PublicKey> = g
        .notes
        .iter()
        .map(|n| n.pubkey)
        .filter(|pk| !g.profiles.contains_key(pk))
        .collect();
    if !missing.is_empty() {
        let more = post::gather(
            app.core.ensure_profiles(missing),
            Duration::from_millis(1200),
        )
        .await;
        g.profiles.extend(more.profiles);
    }
    g.notes.sort_by_key(|e| e.created_at);
    let body = html! {
        @if g.notes.is_empty() {
            p class="state" { "Couldn't find this post. It may have been deleted, or no relay has it." }
        }
        @for ev in &g.notes { (post::card(ev, &g.profiles, ev.id == id)) }
    };
    shell::page(&app, "Post", Nav::None, body)
}
