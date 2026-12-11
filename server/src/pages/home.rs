//! Home: the composer and the feed of the people you follow. #5 brings
//! endless scroll, new posts and the caught-up ensō.

use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::extract::State;
use axum::response::Response;
use maud::html;

use crate::pages::post;
use crate::shell::{self, Nav};
use crate::state::{App, Shared};

/// How long Home waits for relays before showing what it has.
const DEADLINE: Duration = Duration::from_millis(2500);

pub async fn page(State(app): State<Shared>) -> Response {
    render(&app).await
}

pub async fn render(app: &App) -> Response {
    let kinds = satori_core::store::visible_kinds();
    let rx = if app.bootstrapped.swap(true, Ordering::SeqCst) {
        app.core.refresh(kinds, None)
    } else {
        app.core.bootstrap(kinds)
    };
    let g = post::gather(rx, DEADLINE).await;
    let body = html! {
        @if let Some(e) = &g.failed {
            p class="notice error" role="alert" { "Couldn't load your feed. " (e) }
        }
        @if g.notes.is_empty() {
            p class="state" { "Nothing here yet. Follow people and their posts show up here." }
        }
        @for ev in &g.notes { (post::card(ev, &g.profiles, false)) }
    };
    shell::page(app, "Home", Nav::Home, body)
}
