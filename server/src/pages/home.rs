//! Home: the feed of the people you follow, newest first, with older
//! posts loading as you scroll, all the way to the end of history, where
//! the ensō says you're caught up (design.md, Home). Reloading shows new
//! posts; the new posts pill comes with #21 in 0.10.0.
//!
//! Without JavaScript the same pages work as plain links: "Older posts"
//! opens the next page.

use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::Response;
use maud::html;
use serde::Deserialize;

use crate::pages::actions::Mine;
use crate::pages::post;
use crate::shell::{self, Nav};
use crate::state::{App, Shared};

/// How long a page waits when the store has nothing and relays are slow.
const DEADLINE: Duration = Duration::from_secs(4);

#[derive(Deserialize)]
pub struct HomeQuery {
    /// Show posts older than this (Unix seconds): the next page down.
    until: Option<u64>,
    /// Posts the previous page showed (`post::list`).
    seen: Option<String>,
}

pub async fn page(
    State(app): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<HomeQuery>,
) -> Response {
    match q.until {
        Some(until) => {
            older(
                &app,
                until,
                q.seen.as_deref(),
                shell::is_fragment_request(&headers),
            )
            .await
        }
        None => render(&app).await,
    }
}

/// The first page: what the store has, topped up from relays.
pub async fn render(app: &App) -> Response {
    let kinds = satori_core::store::visible_kinds();
    let rx = if app.bootstrapped.swap(true, Ordering::SeqCst) {
        app.core.refresh(kinds, None)
    } else {
        app.core.bootstrap(kinds)
    };
    let mut g = post::gather(rx, DEADLINE).await;
    post::fill_profiles(&app.core, &mut g).await;
    let mine = Mine::now(app);
    let body = html! {
        h1 class="visually-hidden" { "Home" }
        @if let Some(e) = &g.failed {
            div class="notice error" role="alert" {
                p { "Couldn't load your feed." }
                p class="detail" { (e) }
                a class="button" href="/" { "Retry" }
            }
        }
        @if g.notes.is_empty() && g.failed.is_none() {
            p class="state" { "No posts yet. Follow people to see their posts here." }
        } @else {
            div class="feed" { (post::list(&g, &mine, |until| format!("/?until={until}"))) }
        }
    };
    shell::page(app, "Home", Nav::Home, body)
}

/// The page below `until`. With JavaScript it's a fragment that replaces
/// the "Older posts" link it came from; without, a page of its own.
async fn older(app: &App, until: u64, seen: Option<&str>, fragment: bool) -> Response {
    let kinds = satori_core::store::visible_kinds();
    let mut g = post::gather(app.core.older(until, kinds), post::RELAY_READ).await;
    post::drop_seen(&mut g, seen);
    post::fill_profiles(&app.core, &mut g).await;
    if g.has_more.is_none() && g.failed.is_none() {
        // No answer in time: offer the same page again rather than an end.
        g.failed = Some("The relays didn't answer in time.".into());
    }
    let mine = Mine::now(app);
    let list = html! {
        @if let Some(e) = &g.failed {
            div class="notice error" role="alert" id="more" {
                p { "Couldn't load older posts." }
                p class="detail" { (e) }
                a class="button" href={ "/?until=" (until) "&seen=" (seen.unwrap_or("")) } { "Retry" }
            }
        } @else {
            (post::list(&g, &mine, |until| format!("/?until={until}")))
        }
    };
    let mut res = if fragment {
        shell::fragment(list)
    } else {
        shell::page(
            app,
            "Older posts",
            Nav::Home,
            html! {
                h1 class="visually-hidden" { "Older posts" }
                div class="feed" { (list) }
                p class="state" { a href="/" { "Back to the newest posts" } }
            },
        )
    };
    // The same address answers with a fragment or a page.
    res.headers_mut()
        .insert(header::VARY, HeaderValue::from_static("H-Request"));
    res
}
