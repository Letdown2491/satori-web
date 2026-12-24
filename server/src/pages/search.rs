//! Search (NIP-50; #14): people and posts, with 0.7's filters (`#tag`,
//! `by:`, `p:`, `has:`, `site:`, `since:`, `until:`). The core does the
//! asking (`Core::find`): dedicated search relays, and an author's own
//! relays for `by:`.
//!
//! Results follow the typing: a short pause swaps just the results in
//! place. Enter is an ordinary search, so its address can be shared and
//! works without JavaScript. Something that is already an address (an
//! npub, a note, an nevent) opens instead of being searched for. A private
//! key goes nowhere.

use std::collections::HashMap;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::manager::{FeedEvent, Profile};
use satori_core::tripwire::has_private_key;
use serde::Deserialize;

use crate::pages::actions::Mine;
use crate::pages::post::{self, Place};
use crate::render;
use crate::shell::{self, Nav};
use crate::state::Shared;
use crate::state::{App, Flash};

/// How long a search waits for the relays.
const DEADLINE: Duration = Duration::from_secs(8);
/// The shortest query searched as you type.
const LIVE_MIN: usize = 2;

const FILTERS: &str = "Filters: #tag · by:name · p:name · has:image · site:example.com · since:7d";

#[derive(Deserialize, Default)]
pub struct SearchQuery {
    #[serde(default)]
    q: String,
    /// Posts (the default) or people, desktop's two tabs.
    #[serde(default)]
    tab: Tab,
    /// Searched from a column: its links change only the column.
    #[serde(default)]
    col: bool,
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Tab {
    #[default]
    Posts,
    People,
}

impl Tab {
    fn key(self) -> &'static str {
        match self {
            Tab::Posts => "posts",
            Tab::People => "people",
        }
    }
}

const PRIVATE_KEY: &str = "That looks like a private key (nsec…), so Satori didn't search for it. Clear it, and never share it with anyone.";

/// GET /search: the page, or with a query, its results.
pub async fn page(
    State(app): State<Shared>,
    headers: HeaderMap,
    Query(sq): Query<SearchQuery>,
) -> Response {
    let q = sq.q.trim().to_string();
    if has_private_key(&q) {
        // Back to an empty search, so the key isn't left in the address,
        // the title or the field.
        app.flash(Flash::Error(PRIVATE_KEY.into()));
        return shell::load(&headers, "/search");
    }
    if let Some(to) = address(&q) {
        return Redirect::to(&to).into_response();
    }
    let results = if q.is_empty() {
        None
    } else {
        Some(results(&app, &q, sq.tab, false).await)
    };
    let body = html! {
        form id="search-form" class="search-form" method="get" action="/search" role="search" {
            label for="search-q" class="visually-hidden" { "Search people and posts" }
            input id="search-q" type="search" name="q" value=(q) autocomplete="off" autofocus[q.is_empty()]
                placeholder="Search people and posts"
                h-get="/search/results" h-trigger="input debounce:500ms" h-include="#search-form"
                h-target="#search-results" h-swap="inner" h-push-url="false" h-sync="abort"
                h-indicator="#search-results";
            input type="hidden" name="tab" value=(sq.tab.key());
            button type="submit" { "Search" }
        }
        div id="search-results" class="search-results" aria-live="polite" {
            @match results {
                Some(r) => (r),
                None => (seek()),
            }
        }
    };
    let title = if q.is_empty() {
        "Search".to_string()
    } else {
        format!("{q} · Search")
    };
    shell::page(&app, &title, Nav::Search, body)
}

/// GET /search/results: the results alone, for searching as you type.
pub async fn live(
    State(app): State<Shared>,
    headers: HeaderMap,
    Query(sq): Query<SearchQuery>,
) -> Response {
    let q = sq.q.trim().to_string();
    if has_private_key(&q) {
        if !shell::is_helm_request(&headers) {
            app.flash(Flash::Error(PRIVATE_KEY.into()));
            return Redirect::to("/search").into_response();
        }
        return shell::fragment(html! {
            p class="notice error" role="alert" { (PRIVATE_KEY) }
        });
    }
    if !shell::is_helm_request(&headers) {
        return Redirect::to(&format!("/search?q={}&tab={}", urlencode(&q), sq.tab.key()))
            .into_response();
    }
    if let Some(to) = address(&q) {
        return shell::fragment(html! {
            p class="state" { a href=(to) { "Open " (q) } }
        });
    }
    if q.chars().count() < LIVE_MIN {
        return shell::fragment(seek());
    }
    shell::fragment(results(&app, &q, sq.tab, sq.col).await)
}

/// Search as a column (desktop's, D68): the field, and the results under
/// it, searched in place as you type or press Search.
pub fn column() -> Markup {
    html! {
        form id="search-form-col" class="search-form" method="get" action="/search/results" role="search"
            h-target="#search-results-col" h-swap="inner" h-push-url="false" {
            label for="search-q-col" class="visually-hidden" { "Search people and posts" }
            input id="search-q-col" type="search" name="q" autocomplete="off" placeholder="Search people and posts"
                h-get="/search/results" h-trigger="input debounce:500ms" h-include="#search-form-col"
                h-target="#search-results-col" h-swap="inner" h-push-url="false" h-sync="abort"
                h-indicator="#search-results-col";
            input type="hidden" name="col" value="true";
            button type="submit" { "Search" }
        }
        div id="search-results-col" class="search-results" aria-live="polite" { (seek()) }
    }
}

/// A link to other results: the page, or in a column, the results alone
/// swapped into it.
fn results_link(q: &str, tab: Tab, col: bool) -> (String, Option<&'static str>) {
    if col {
        (
            format!(
                "/search/results?q={}&tab={}&col=true",
                urlencode(q),
                tab.key()
            ),
            Some("#search-results-col"),
        )
    } else {
        (
            format!("/search?q={}&tab={}", urlencode(q), tab.key()),
            None,
        )
    }
}

/// What shows before a search: the filters.
fn seek() -> Markup {
    html! {
        div class="search-empty" {
            p class="state" { "Search for people and posts." }
            p class="settings-hint" { (FILTERS) }
            p class="settings-hint" { a href="/relays" { "Browse a relay" } }
        }
    }
}

/// Where a query goes when it's already the address of something.
fn address(q: &str) -> Option<String> {
    let id = q.strip_prefix("nostr:").unwrap_or(q);
    if id.starts_with("npub1") || id.starts_with("nprofile1") {
        return satori_core::search::key_of(id).map(|pk| format!("/p/{}", render::npub(&pk)));
    }
    if id.starts_with("note1") || id.starts_with("nevent1") {
        return post::parse_event_id(id).map(|e| format!("/e/{}", post::note_id(&e)));
    }
    None
}

/// Posts and People, desktop's tabs: links, so they work without
/// JavaScript, carrying the query.
fn tabs(q: &str, tab: Tab, col: bool) -> Markup {
    html! {
        nav class="feed-types search-tabs" aria-label="Search for" {
            @for t in [Tab::Posts, Tab::People] {
                @let (href, target) = results_link(q, t, col);
                a href=(href) h-target=[target] h-swap=[target.map(|_| "inner")] aria-current=[(t == tab).then_some("page")] {
                    @match t { Tab::Posts => "Posts", Tab::People => "People" }
                }
            }
        }
    }
}

async fn results(app: &App, q: &str, tab: Tab, col: bool) -> Markup {
    let mut rx = app.core.find(q.to_string());
    let answer = tokio::time::timeout(DEADLINE, async {
        while let Some(ev) = rx.recv().await {
            match ev {
                FeedEvent::Found {
                    people,
                    notes,
                    profiles,
                } => return Ok((people, notes, profiles)),
                FeedEvent::Failed(e) => return Err(e),
                _ => {}
            }
        }
        Err("The search stopped.".to_string())
    })
    .await;
    let (people, notes, profiles) = match answer {
        Ok(Ok(found)) => found,
        Ok(Err(e)) => return problem(q, &e),
        Err(_) => return problem(q, "The search relays didn't answer in time."),
    };
    let mut known: HashMap<PublicKey, Profile> =
        profiles.into_iter().map(|p| (p.pubkey, p)).collect();
    for p in &people {
        known.entry(p.pubkey).or_insert_with(|| p.clone());
    }
    let mine = Mine::now(app);
    html! {
        (tabs(q, tab, col))
        @match tab {
            Tab::People => {
                @if people.is_empty() {
                    div class="search-empty" { p class="state" { "No one found for “" (q) "”." } }
                } @else {
                    p class="search-note" { "From the profiles your relays have sent." }
                    ul class="people compact" { @for p in &people { (person(p)) } }
                }
            }
            Tab::Posts => {
                @if notes.is_empty() {
                    div class="search-empty" {
                        p class="state" { "No posts found for “" (q) "”." }
                        @if !people.is_empty() {
                            p class="settings-hint" {
                                @let (href, target) = results_link(q, Tab::People, col);
                                a href=(href) h-target=[target] h-swap=[target.map(|_| "inner")] { @if people.len() == 1 { "1 person found" } @else { (people.len()) " people found" } }
                            }
                        }
                        p class="settings-hint" { (FILTERS) }
                    }
                } @else {
                    div class="feed" {
                        @for ev in &notes { (post::card(ev, &known, Place::Feed, Some(&mine))) }
                    }
                }
            }
        }
    }
}

fn problem(q: &str, detail: &str) -> Markup {
    html! {
        div class="notice error" role="alert" {
            p { "Couldn't search." }
            p class="detail" { (detail) }
            a class="button" href={ "/search?q=" (urlencode(q)) } { "Retry" }
        }
    }
}

/// One person found, on one line as desktop's are: a small picture,
/// the name and the NIP-05 address.
pub fn person(p: &Profile) -> Markup {
    let link = format!("/p/{}", render::npub(&p.pubkey));
    let name = if p.name.is_empty() {
        render::short_key(&p.pubkey)
    } else {
        p.name.clone()
    };
    html! {
        li {
            a class="person" href=(link) {
                (render::avatar(Some(&p.pubkey), Some(p), "inline"))
                span class="person-name" { (name) }
                @if !p.nip05.is_empty() { span class="person-address" { (p.nip05.trim_start_matches("_@")) } }
            }
        }
    }
}

pub fn urlencode(s: &str) -> String {
    serde_urlencoded::to_string([("", s)])
        .map(|e| e[1..].to_string())
        .unwrap_or_default()
}
