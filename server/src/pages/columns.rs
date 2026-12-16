//! Columns on wide screens (#33), as desktop has them (D68, D131): Home
//! becomes a row of feeds, each with its own source menu, type tabs,
//! paging and new posts pill, and a × to close it. The strip's Columns
//! button turns the mode on and off, and its + adds a column. The columns
//! and their sources are kept, so they come back next time.
//!
//! Phones have no columns: there the first column is Home, as it would be
//! without them. Each column's links change only that column; without
//! JavaScript they reload the page with the column changed.

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use serde::Deserialize;
use tokio::task::JoinSet;

use crate::form::Form;
use crate::pages::home::{self, Feed, HomeQuery, Place};
use crate::pages::settings::{prefs, update_prefs};
use crate::shell;
use crate::state::{App, Flash, Shared};

/// As many columns as desktop allows.
pub const CAP: usize = 6;

/// The columns, as feeds. With none kept yet, one of Follows.
pub fn feeds() -> Vec<Feed> {
    let kept = prefs().columns;
    if kept.is_empty() {
        return vec![Feed::follows()];
    }
    kept.iter().take(CAP).map(|q| Feed::parse(q)).collect()
}

fn save(feeds: &[Feed]) -> std::io::Result<()> {
    let list: Vec<String> = feeds.iter().map(Feed::query).collect();
    update_prefs(|p| p.columns = list)
}

/// Home in columns mode: every column, loaded side by side.
pub async fn view(app: &Shared) -> Response {
    let feeds = feeds();
    let closable = feeds.len() > 1;
    let mut set = JoinSet::new();
    for (i, feed) in feeds.into_iter().enumerate() {
        let app = app.clone();
        set.spawn(async move { (i, column(&app, i, &feed, closable).await) });
    }
    let mut columns: Vec<(usize, Markup)> = set.join_all().await;
    columns.sort_by_key(|(i, _)| *i);
    let body = html! {
        h1 class="visually-hidden" { "Home" }
        div class="columns" {
            @for (_, c) in &columns { (c) }
        }
    };
    shell::columns_page(app, "Home", body)
}

/// One column: its source menu and ×, its type tabs, its posts.
async fn column(app: &App, i: usize, feed: &Feed, closable: bool) -> Markup {
    let place = Place::Column(i);
    let posts = home::posts(app, feed, place).await;
    html! {
        section class="column" id={ "col-" (i) } aria-label=(feed.source.label()) {
            div class="column-head" {
                (home::source_menu(feed, place))
                @if closable {
                    form method="post" action="/columns/close" class="column-close" {
                        input type="hidden" name="col" value=(i);
                        button class="quiet" title="Close column" aria-label={ "Close the " (feed.source.label()) " column" } { "×" }
                    }
                }
            }
            (home::types(feed, place))
            (posts)
        }
    }
}

#[derive(Deserialize)]
pub struct SetQuery {
    col: usize,
    #[serde(flatten)]
    feed: HomeQuery,
}

/// GET /columns/set: point a column at another source or type. From a
/// column's own link, the answer is that column; otherwise Home.
pub async fn set(
    State(app): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<SetQuery>,
) -> Response {
    // A GET, so a link from another site could otherwise change a column.
    if !crate::auth::same_origin(&headers) {
        return Redirect::to("/").into_response();
    }
    let mut feeds = feeds();
    let Some(slot) = feeds.get_mut(q.col) else {
        return Redirect::to("/").into_response();
    };
    let feed = Feed::from(&q.feed);
    *slot = feed.clone();
    home::remember(&feed.source);
    if let Err(e) = save(&feeds) {
        app.flash(Flash::Error(format!(
            "Couldn't keep the column. {}",
            crate::render::sentence(&e.to_string())
        )));
    }
    if shell::is_fragment_request(&headers) {
        return shell::fragment(column(&app, q.col, &feed, feeds.len() > 1).await);
    }
    Redirect::to("/").into_response()
}

/// POST /columns/add: a new column of Follows, at the end.
pub async fn add(State(app): State<Shared>) -> Response {
    let mut feeds = feeds();
    if feeds.len() >= CAP {
        app.flash(Flash::Error(format!("Satori shows up to {CAP} columns.")));
    } else {
        feeds.push(Feed::follows());
        if let Err(e) = save(&feeds) {
            app.flash(Flash::Error(format!(
                "Couldn't add the column. {}",
                crate::render::sentence(&e.to_string())
            )));
        }
    }
    home_page()
}

#[derive(Deserialize)]
pub struct CloseForm {
    col: usize,
}

/// POST /columns/close: close a column. The last one stays.
pub async fn close(State(app): State<Shared>, Form(f): Form<CloseForm>) -> Response {
    let mut feeds = feeds();
    if feeds.len() > 1 && f.col < feeds.len() {
        feeds.remove(f.col);
        if let Err(e) = save(&feeds) {
            app.flash(Flash::Error(format!(
                "Couldn't close the column. {}",
                crate::render::sentence(&e.to_string())
            )));
        }
    }
    home_page()
}

/// POST /columns/toggle: columns mode on or off.
pub async fn toggle(State(app): State<Shared>) -> Response {
    if let Err(e) = update_prefs(|p| p.columns_on = !p.columns_on) {
        app.flash(Flash::Error(format!(
            "Couldn't change that. {}",
            crate::render::sentence(&e.to_string())
        )));
    }
    home_page()
}

fn home_page() -> Response {
    shell::whole_page(Redirect::to("/").into_response(), "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_keeps_its_source_and_type() {
        for q in [
            "",
            "tag=nostr",
            "tag=nostr&type=articles",
            "type=photos",
            "relay=wss%3A%2F%2Frelay.example.com",
        ] {
            assert_eq!(Feed::parse(q).query(), q, "{q}");
        }
        // A relay can't be filtered by type, and junk is Follows.
        assert_eq!(
            Feed::parse("relay=wss%3A%2F%2Frelay.example.com&type=notes").query(),
            "relay=wss%3A%2F%2Frelay.example.com"
        );
        assert_eq!(Feed::parse("tag=&type=nope").query(), "");
    }
}
