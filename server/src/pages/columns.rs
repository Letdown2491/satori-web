//! Columns on wide screens (#33), as desktop has them (D68, D131, D163,
//! D169): Home becomes a row of columns, each a feed with its own source
//! menu, type tabs, paging and new posts pill, or Notifications, or
//! Search. The strip's Columns button turns the mode on and off. While it
//! is on, the strip leaves out Home, and Search and Notifications once
//! they have a column, since the columns are those screens; its + opens a
//! menu that adds a feed column, Notifications or Search, or a feed of a
//! hashtag or relay. The columns are kept, so they come back next time.
//!
//! Phones have no columns: there the first feed column is Home. Each
//! column's links change only that column; without JavaScript they
//! reload the page with the column changed.

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use serde::Deserialize;
use tokio::task::JoinSet;

use crate::form::Form;
use crate::pages::home::{self, Feed, HomeQuery, Place, Source};
use crate::pages::settings::{prefs, update_prefs};
use crate::shell;
use crate::state::{App, Flash, Shared};

/// As many columns as desktop allows.
pub const CAP: usize = 6;

/// What a column shows.
#[derive(Clone, PartialEq, Debug)]
pub enum Column {
    Feed(Feed),
    Notifications,
    Search,
}

impl Column {
    /// How the column is kept: a feed's query, or the screen's name.
    fn key(&self) -> String {
        match self {
            Column::Feed(feed) => feed.query(),
            Column::Notifications => "notifications".into(),
            Column::Search => "search".into(),
        }
    }

    fn parse(kept: &str) -> Self {
        match kept {
            "notifications" => Column::Notifications,
            "search" => Column::Search,
            q => Column::Feed(Feed::parse(q)),
        }
    }

    fn label(&self) -> String {
        match self {
            Column::Feed(feed) => feed.source.label(),
            Column::Notifications => "Notifications".into(),
            Column::Search => "Search".into(),
        }
    }
}

/// The columns. Before any are kept, desktop's first-run three (D98):
/// Follows, Articles and Notifications.
pub fn columns() -> Vec<Column> {
    let kept = prefs().columns;
    if kept.is_empty() {
        return vec![
            Column::Feed(Feed::follows()),
            Column::Feed(Feed::parse("type=articles")),
            Column::Notifications,
        ];
    }
    kept.iter().take(CAP).map(|k| Column::parse(k)).collect()
}

fn save(columns: &[Column]) -> std::io::Result<()> {
    let list: Vec<String> = columns.iter().map(Column::key).collect();
    update_prefs(|p| p.columns = list)
}

/// Home in columns mode: every column, loaded side by side.
pub async fn view(app: &Shared) -> Response {
    let columns = columns();
    let closable = columns.len() > 1;
    // On phones only one column shows: the first feed, as Home.
    let lead = columns
        .iter()
        .position(|c| matches!(c, Column::Feed(_)))
        .unwrap_or(0);
    let fresh = app.fresh_column.lock().unwrap().take();
    let mut set = JoinSet::new();
    for (i, col) in columns.into_iter().enumerate() {
        let app = app.clone();
        let look = Look {
            closable,
            lead: i == lead,
            fresh: fresh == Some(i),
        };
        set.spawn(async move { (i, column(&app, i, &col, look).await) });
    }
    let mut shown: Vec<(usize, Markup)> = set.join_all().await;
    shown.sort_by_key(|(i, _)| *i);
    let body = html! {
        h1 class="visually-hidden" { "Home" }
        div class="columns" {
            @for (_, c) in &shown { (c) }
        }
    };
    shell::columns_page(app, "Home", body)
}

/// How a column is drawn besides what it shows.
#[derive(Clone, Copy)]
struct Look {
    /// It has a ×: there is more than one column.
    closable: bool,
    /// It is Home on phones: the first feed column.
    lead: bool,
    /// It was just added or asked for.
    fresh: bool,
}

/// One column: its name (a feed's is its source menu) and ×, then what
/// it shows.
async fn column(app: &App, i: usize, col: &Column, look: Look) -> Markup {
    let Look { closable, .. } = look;
    let close = html! {
        @if closable {
            form method="post" action="/columns/close" class="column-close" {
                input type="hidden" name="col" value=(i);
                button class="quiet" title="Close column" aria-label={ "Close the " (col.label()) " column" } { "×" }
            }
        }
    };
    let class = format!(
        "column{}{}",
        if look.lead { " lead" } else { "" },
        if look.fresh { " fresh" } else { "" }
    );
    match col {
        Column::Feed(feed) => {
            let place = Place::Column(i);
            let posts = home::posts(app, feed, place, false).await;
            html! {
                section class=(class) id={ "col-" (i) } aria-label=(col.label()) {
                    div class="column-head" { (home::source_menu(feed, place)) (close) }
                    (home::types(feed, place))
                    (posts)
                }
            }
        }
        Column::Notifications => {
            let notifications = crate::pages::notifications::column(app).await;
            html! {
                section class=(class) id={ "col-" (i) } aria-label="Notifications" {
                    div class="column-head" { h2 { "Notifications" } (close) }
                    (notifications)
                }
            }
        }
        Column::Search => html! {
            section class=(class) id={ "col-" (i) } aria-label="Search" {
                div class="column-head" { h2 { "Search" } (close) }
                (crate::pages::search::column())
            }
        },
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
    let mut columns = columns();
    // Only a feed column has a source and type to change.
    let Some(slot @ Column::Feed(_)) = columns.get_mut(q.col) else {
        return Redirect::to("/").into_response();
    };
    let feed = Feed::from(&q.feed);
    *slot = Column::Feed(feed.clone());
    home::remember(&feed.source);
    if let Err(e) = save(&columns) {
        app.flash(Flash::Error(format!(
            "Couldn't keep the column. {}",
            crate::render::sentence(&e.to_string())
        )));
    }
    if shell::is_fragment_request(&headers) {
        let look = Look {
            closable: columns.len() > 1,
            lead: columns.iter().position(|c| matches!(c, Column::Feed(_))) == Some(q.col),
            fresh: false,
        };
        return shell::fragment(column(&app, q.col, &Column::Feed(feed), look).await);
    }
    Redirect::to("/").into_response()
}

#[derive(Deserialize, Default)]
pub struct AddForm {
    /// feed, notifications or search; or a hashtag or relay to read.
    #[serde(default)]
    kind: String,
    #[serde(default)]
    tag: String,
    #[serde(default)]
    relay: String,
}

/// POST /columns/add: the + menu's choice, at the end. Notifications and
/// Search have one column each, and a hashtag or relay that already has
/// one is shown instead of added twice, as on desktop.
pub async fn add(
    State(app): State<Shared>,
    headers: HeaderMap,
    Form(f): Form<AddForm>,
) -> Response {
    let mut columns = columns();
    let wanted = if !f.tag.trim().is_empty() {
        match Source::hashtag(&f.tag) {
            Some(source) => Column::Feed(Feed::of(source)),
            None => return home_page(),
        }
    } else if !f.relay.trim().is_empty() {
        match Source::relay(&f.relay) {
            Some(source) => Column::Feed(Feed::of(source)),
            None => {
                app.flash(Flash::Error(
                    "That isn't a relay address. Try one like relay.example.com.".into(),
                ));
                return home_page();
            }
        }
    } else {
        match f.kind.as_str() {
            "notifications" => Column::Notifications,
            "search" => Column::Search,
            _ => Column::Feed(Feed::follows()),
        }
    };
    let once = !matches!(&wanted, Column::Feed(feed) if feed.source == Source::Follows);
    if once && let Some(i) = columns.iter().position(|c| same_place(c, &wanted)) {
        return arrive(&app, &headers, i);
    }
    if columns.len() >= CAP {
        app.flash(Flash::Error(format!("Satori shows up to {CAP} columns.")));
        return home_page();
    }
    if let Column::Feed(feed) = &wanted
        && feed.source != Source::Follows
    {
        home::remember(&feed.source);
    }
    columns.push(wanted);
    if let Err(e) = save(&columns) {
        app.flash(Flash::Error(format!(
            "Couldn't add the column. {}",
            crate::render::sentence(&e.to_string())
        )));
        return home_page();
    }
    arrive(&app, &headers, columns.len() - 1)
}

/// Whether two columns show the same thing: a hashtag or relay feed
/// whatever its type, or the same screen.
fn same_place(a: &Column, b: &Column) -> bool {
    match (a, b) {
        (Column::Feed(x), Column::Feed(y)) => x.source == y.source,
        _ => a == b,
    }
}

/// Which of Search and Notifications have a column, for the strip.
pub fn pinned() -> (bool, bool) {
    let columns = columns();
    (
        columns.contains(&Column::Search),
        columns.contains(&Column::Notifications),
    )
}

/// How many columns there are, for the strip's +.
pub fn count() -> usize {
    columns().len()
}

#[derive(Deserialize)]
pub struct CloseForm {
    col: usize,
}

/// POST /columns/close: close a column. The last one stays.
pub async fn close(State(app): State<Shared>, Form(f): Form<CloseForm>) -> Response {
    let mut columns = columns();
    if columns.len() > 1 && f.col < columns.len() {
        columns.remove(f.col);
        if let Err(e) = save(&columns) {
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

/// Home, at column `i`: the column is washed for a moment and the row
/// scrolls to it, so the jump reads as that column arriving (D163). With
/// JavaScript the add forms' `h-scroll` finds it by its class; without,
/// the address's anchor does.
fn arrive(app: &App, headers: &HeaderMap, i: usize) -> Response {
    *app.fresh_column.lock().unwrap() = Some(i);
    if shell::is_helm_request(headers) {
        return home_page();
    }
    Redirect::to(&format!("/#col-{i}")).into_response()
}

/// Home, after a change to the columns.
fn home_page() -> Response {
    shell::whole_page(Redirect::to("/").into_response(), "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_is_kept_by_what_it_shows() {
        for col in [
            Column::Notifications,
            Column::Search,
            Column::Feed(Feed::parse("tag=nostr&type=articles")),
            Column::Feed(Feed::follows()),
        ] {
            assert_eq!(Column::parse(&col.key()), col);
        }
        // A hashtag column is the same place whatever its type.
        assert!(same_place(
            &Column::Feed(Feed::parse("tag=nostr")),
            &Column::Feed(Feed::parse("tag=nostr&type=photos"))
        ));
        assert!(!same_place(&Column::Search, &Column::Notifications));
    }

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
