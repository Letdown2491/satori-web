//! Your Bookmarks and Lists (#16), as desktop's: Bookmarks is a feed of
//! what you've saved (the private kind 10003 and the public "bookmarks"
//! set merged), Lists your NIP-51 people lists (kind 30000), each opening
//! to its members. A private list's members are encrypted to you, so
//! they load once the page is up and your signer can be asked.

use std::collections::HashMap;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::manager::{FeedEvent, NostrList, Profile};

use crate::pages::actions::Mine;
use crate::pages::post::{self, Place};
use crate::pages::search::{person, urlencode};
use crate::render;
use crate::shell::{self, Nav};
use crate::state::App;
use crate::state::Shared;

/// How long a page waits on relays before showing what it has.
const WAIT: Duration = Duration::from_secs(5);

// --- bookmarks --------------------------------------------------------------

/// GET /bookmarks: what you've saved, newest first.
pub async fn bookmarks(State(app): State<Shared>) -> Response {
    let mut g = post::gather(app.core.bookmarked_notes(), WAIT).await;
    g.notes.sort_by_key(|e| std::cmp::Reverse(e.created_at));
    post::fill_profiles(&app.core, &mut g).await;
    let mine = Mine::now(&app);
    let saved = app.core.bookmarked_set().len();
    let body = html! {
        @if let Some(e) = &g.failed {
            div class="notice error" role="alert" {
                p { "Couldn't load your bookmarks." }
                p class="detail" { (e) }
                a class="button" href="/bookmarks" { "Retry" }
            }
        } @else if g.notes.is_empty() && saved == 0 {
            p class="state" { "Nothing saved yet. Bookmark a post from the buttons under it." }
        } @else if g.notes.is_empty() {
            p class="state" { "Your bookmarks couldn't be found on your relays yet." }
        } @else if g.notes.len() < saved {
            p class="state quiet" {
                (saved - g.notes.len()) " of your " (saved) " bookmarks couldn't be found. They may have been deleted."
            }
        }
        @for ev in &g.notes { (post::card(ev, &g.profiles, Place::Feed, Some(&mine))) }
    };
    shell::page(&app, "Bookmarks", Nav::None, body)
}

// --- lists ------------------------------------------------------------------

/// Your lists: the store's first, then the relays' when they answer in
/// time.
async fn own_lists(app: &App) -> Vec<NostrList> {
    let mut rx = app.core.own_lists();
    let mut lists = Vec::new();
    let stop = tokio::time::Instant::now() + WAIT;
    while let Ok(Some(l)) = tokio::time::timeout_at(stop, rx.recv()).await {
        lists = l;
    }
    lists
}

fn list_link(l: &NostrList) -> String {
    format!("/lists/{}", urlencode(&l.d))
}

/// GET /lists: your people lists.
pub async fn lists(State(app): State<Shared>) -> Response {
    let lists = own_lists(&app).await;
    let body = html! {
        @if lists.is_empty() {
            p class="state" { "No lists yet. Lists you make in other Nostr apps show here." }
        } @else {
            ul class="list-rows" {
                @for l in &lists {
                    li {
                        a class="list-row" href=(list_link(l)) {
                            span class="list-name" { (l.display()) }
                            span class="card-meta" {
                                (count(l.members.len()))
                                @if !l.event.content.is_empty() { " · some private" }
                            }
                        }
                    }
                }
            }
        }
    };
    shell::page(&app, "Lists", Nav::None, body)
}

fn count(n: usize) -> String {
    match n {
        1 => "1 person".into(),
        n => format!("{n} people"),
    }
}

/// The members' profiles: the cache's, then what relays send in a moment.
async fn names(app: &App, who: &[PublicKey]) -> HashMap<PublicKey, Profile> {
    let mut out: HashMap<PublicKey, Profile> = who
        .iter()
        .filter_map(|pk| app.core.profile_of(pk).map(|p| (*pk, p)))
        .collect();
    let missing: Vec<PublicKey> = who
        .iter()
        .filter(|pk| !out.contains_key(pk))
        .copied()
        .collect();
    if missing.is_empty() {
        return out;
    }
    let mut rx = app.core.ensure_profiles(missing);
    let stop = tokio::time::Instant::now() + Duration::from_millis(1500);
    while let Ok(Some(ev)) = tokio::time::timeout_at(stop, rx.recv()).await {
        if let FeedEvent::Profiles(ps) = ev {
            out.extend(ps.into_iter().map(|p| (p.pubkey, p)));
        }
    }
    out
}

/// A member: their profile, or their key until it arrives.
fn member(pk: &PublicKey, profiles: &HashMap<PublicKey, Profile>) -> Markup {
    match profiles.get(pk) {
        Some(p) => person(p),
        None => html! {
            li {
                a class="person" href={ "/p/" (render::npub(pk)) } {
                    (render::avatar(Some(pk), None, "sm"))
                    span class="person-text" { span class="person-name" { (render::short_key(pk)) } }
                }
            }
        },
    }
}

/// GET /lists/{d}: one list's members.
pub async fn list(State(app): State<Shared>, Path(d): Path<String>) -> Response {
    let lists = own_lists(&app).await;
    let Some(l) = lists.into_iter().find(|l| l.d == d) else {
        return (
            StatusCode::NOT_FOUND,
            shell::page(
                &app,
                "Lists",
                Nav::None,
                html! { p class="state" { "That list isn't one of yours, or it was deleted." } },
            ),
        )
            .into_response();
    };
    let profiles = names(&app, &l.members).await;
    let private = !l.event.content.is_empty();
    let body = html! {
        p class="back-link" { a href="/lists" { "← Lists" } }
        @if l.members.is_empty() && !private {
            p class="state" { "Nobody on this list yet." }
        }
        @if !l.members.is_empty() {
            ul class="people" { @for pk in &l.members { (member(pk, &profiles)) } }
        }
        @if private {
            // Encrypted to you: asked for once the page is up.
            section id="private-members" h-get={ (list_link(&l)) "/private" } h-trigger="load"
                h-target="#private-members" h-swap="outer" h-push-url="false" {
                h2 class="settings-group" { "Private" }
                p class="state" { "Waiting for your signer to decrypt them…" }
                noscript { p class="state" { "Private members need JavaScript, for your signer." } }
            }
        }
    };
    shell::page(&app, &l.display(), Nav::None, body)
}

/// GET /lists/{d}/private: a list's private members, decrypted.
pub async fn private(State(app): State<Shared>, Path(d): Path<String>) -> Response {
    let lists = own_lists(&app).await;
    let Some(l) = lists.into_iter().find(|l| l.d == d) else {
        return shell::fragment(html! {});
    };
    let mut rx = app.core.decrypt_list_members(l.event.clone());
    let members = tokio::time::timeout(Duration::from_secs(30), rx.recv())
        .await
        .ok()
        .flatten();
    let profiles = match members.as_deref() {
        Some(m) => names(&app, m).await,
        None => HashMap::new(),
    };
    shell::fragment(html! {
        section id="private-members" {
            h2 class="settings-group" { "Private" }
            @match &members {
                None => p class="state" { "Your signer didn't decrypt them. Reload to ask again." },
                Some(m) if m.is_empty() => p class="state" { "Nobody here, or they couldn't be decrypted." },
                Some(m) => ul class="people" { @for pk in m { (member(pk, &profiles)) } },
            }
        }
    })
}
