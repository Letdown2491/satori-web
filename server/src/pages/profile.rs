//! A profile: who someone is, their pinned posts, then their posts with
//! endless scroll, as Home pages (design.md, Posts and Home). Follow and
//! mute publish through the core; with an extension, the signing goes
//! through the browser like any other action.

use crate::render::sentence;
use std::collections::HashMap;
use std::time::Duration;

use crate::form::Form;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::manager::Profile;
use serde::Deserialize;

use crate::pages::actions::Mine;
use crate::pages::post::{self, Place};
use crate::render;
use crate::shell::{self, Nav};
use crate::signer::{self, Outcome};
use crate::state::{App, Flash, Shared};

/// A person from a link: `npub`, `nprofile` or hex.
pub fn parse_person(s: &str) -> Option<PublicKey> {
    if let Ok(p) = Nip19Profile::from_bech32(s) {
        return Some(p.public_key);
    }
    PublicKey::parse(s).ok()
}

#[derive(Deserialize)]
pub struct ProfileQuery {
    until: Option<u64>,
    /// Posts the previous page showed (`post::list`).
    seen: Option<String>,
    /// Without JavaScript: wait for the posts and show them in the page.
    #[serde(default)]
    posts: bool,
}

pub async fn page(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(q): Query<ProfileQuery>,
) -> Response {
    let Some(pk) = parse_person(&id) else {
        return not_found();
    };
    if let Some(until) = q.until {
        return older(
            &app,
            pk,
            until,
            q.seen.as_deref(),
            shell::is_fragment_request(&headers),
        )
        .await;
    }
    render(&app, pk, q.posts).await
}

/// The page shows who they are at once; their posts, which wait on
/// relays, load in place below (design.md, States: loading).
async fn render(app: &App, pk: PublicKey, with_posts: bool) -> Response {
    let muted = app.core.is_muted(&pk);
    // Without JavaScript the posts come first, so the header can use what
    // their relay read found.
    let posts = if with_posts && !muted {
        Some(posts(app, pk, false).await)
    } else {
        None
    };
    let mut profiles = HashMap::new();
    match app.core.profile_of(&pk) {
        Some(p) => {
            profiles.insert(pk, p);
        }
        None => {
            let mut rx = app.core.ensure_profiles(vec![pk]);
            let stop = tokio::time::Instant::now() + Duration::from_millis(1500);
            while let Ok(Some(ev)) = tokio::time::timeout_at(stop, rx.recv()).await {
                if let satori_core::manager::FeedEvent::Profiles(ps) = ev {
                    profiles.extend(ps.into_iter().map(|p| (p.pubkey, p)));
                }
            }
        }
    }
    let profile = profiles.get(&pk).cloned();
    let name = render::name(&pk, &profiles);
    let link = format!("/p/{}", render::npub(&pk));
    let body = html! {
        h1 class="visually-hidden" { (name) }
        (header(app, pk, profile.as_ref(), &profiles, muted, false))
        @if muted {
            div class="notice" role="status" {
                p { "You muted " (name) ". Their posts are hidden." }
                (mute_form(&link, &name, true))
            }
        } @else {
            @match posts {
                Some(list) => (list),
                None => {
                    div id="posts" h-get={ (link) "/posts" } h-trigger="load" h-target="#posts" h-swap="outer" {
                        p class="state" { "Loading posts…" }
                        noscript { p class="state" { a href={ (link) "?posts=true" } { "Show posts" } } }
                    }
                }
            }
        }
    };
    shell::page(app, &name, Nav::None, body)
}

/// Who they are: banner, avatar, name, address, about, and the buttons.
/// `late` marks the copy a posts fragment carries, which replaces the one
/// on the page once relays have answered (helm.js's `h-oob`).
fn header(
    app: &App,
    pk: PublicKey,
    profile: Option<&Profile>,
    profiles: &HashMap<PublicKey, Profile>,
    muted: bool,
    late: bool,
) -> Markup {
    let me = app.core.pubkey();
    let name = render::name(&pk, profiles);
    let link = format!("/p/{}", render::npub(&pk));
    let banner = profile
        .map(|p| p.banner.as_str())
        .filter(|b| b.starts_with("https://"));
    html! {
        section id="profile" class="profile" aria-label="Profile" h-oob=[late.then_some("outer")] {
            @if let Some(b) = banner {
                img class="banner" src=(render::img_url(b, false)) alt="" decoding="async";
            } @else {
                div class="banner empty" {}
            }
            div class="profile-head" {
                (render::avatar(Some(&pk), profile, "lg"))
                div class="profile-actions" {
                    @if me != Some(pk) {
                        a class="button" href={ "/m/" (render::npub(&pk)) } { "Message" }
                        (follow_button(&link, app.core.is_following(&pk), None))
                        details class="more-menu" h-dismiss {
                            summary aria-label={ "More about " (name) } { "⋮" }
                            div class="menu" role="menu" {
                                (mute_form(&link, &name, muted))
                            }
                        }
                    }
                }
            }
            p class="profile-name" { (name) }
            p class="profile-handle" {
                @match profile.map(|p| p.nip05.as_str()).filter(|n| !n.is_empty()) {
                    Some(nip05) => { (nip05.trim_start_matches("_@")) }
                    None => { (render::short_key(&pk)) }
                }
            }
            @if let Some(about) = profile.map(|p| p.about.as_str()).filter(|a| !a.trim().is_empty()) {
                div class="profile-about" { (render::content(about, profiles)) }
            }
        }
    }
}

/// Their pinned posts and their newest posts, as helm.js loads them.
pub async fn posts_fragment(State(app): State<Shared>, Path(id): Path<String>) -> Response {
    let Some(pk) = parse_person(&id) else {
        return not_found();
    };
    shell::fragment(posts(&app, pk, true).await)
}

/// Their pinned list, then its posts: two relay reads, one after the other.
const PINNED_READ: Duration = Duration::from_secs(9);

/// `late`: this is a fragment loading into a page whose header may have
/// shown before the profile arrived, so it brings the header too.
async fn posts(app: &App, pk: PublicKey, late: bool) -> Markup {
    let (mut g, mut pinned) = tokio::join!(
        post::gather(app.core.profile(pk), post::RELAY_READ),
        post::gather(app.core.pinned_notes(pk), PINNED_READ)
    );
    post::fill_profiles(&app.core, &mut pinned).await;
    g.profiles.extend(pinned.profiles.clone());
    post::fill_profiles(&app.core, &mut g).await;
    let link = format!("/p/{}", render::npub(&pk));
    let profile = app.core.profile_of(&pk);
    let mut named = g.profiles.clone();
    if let Some(p) = &profile {
        named.insert(pk, p.clone());
    }
    let muted = app.core.is_muted(&pk);
    let mine = Mine::now(app);
    html! {
        @if late && profile.is_some() {
            (header(app, pk, profile.as_ref(), &named, muted, true))
        }
        div id="posts" {
            @if !pinned.notes.is_empty() {
                section class="pinned" aria-label="Pinned posts" {
                    h2 class="section-label" { "Pinned" }
                    @for ev in &pinned.notes { (post::card(ev, &g.profiles, Place::Feed, Some(&mine))) }
                }
            }
            section class="feed" aria-label="Posts" {
                @if let Some(e) = &g.failed {
                    div class="notice error" role="alert" {
                        p { "Couldn't load these posts." }
                        p class="detail" { (e) }
                        a class="button" href={ (link) "?posts=true" } { "Retry" }
                    }
                } @else if g.notes.is_empty() && !g.complete {
                    p class="state" {
                        "Posts are still coming in from relays. "
                        a href={ (link) "?posts=true" } h-get={ (link) "/posts" } h-target="#posts" h-swap="outer" { "Check again" }
                    }
                } @else if g.notes.is_empty() {
                    p class="state" { "No posts yet." }
                } @else {
                    (post::list(&g, &mine, |until| format!("{link}?until={until}")))
                }
            }
        }
    }
}

/// Their posts below `until`, as Home's older pages.
async fn older(
    app: &App,
    pk: PublicKey,
    until: u64,
    seen: Option<&str>,
    fragment: bool,
) -> Response {
    let mut g = post::gather(app.core.profile_older(pk, until), post::RELAY_READ).await;
    post::drop_seen(&mut g, seen);
    post::fill_profiles(&app.core, &mut g).await;
    let link = format!("/p/{}", render::npub(&pk));
    if g.has_more.is_none() && g.failed.is_none() {
        g.failed = Some("The relays didn't answer in time.".into());
    }
    let mine = Mine::now(app);
    let list = html! {
        @if let Some(e) = &g.failed {
            div class="notice error" role="alert" id="more" {
                p { "Couldn't load older posts." }
                p class="detail" { (e) }
                a class="button" href={ (link) "?until=" (until) "&seen=" (seen.unwrap_or("")) } { "Retry" }
            }
        } @else {
            (post::list(&g, &mine, |u| format!("{link}?until={u}")))
        }
    };
    let mut res = if fragment {
        shell::fragment(list)
    } else {
        let name = render::name(&pk, &g.profiles);
        shell::page(
            app,
            &name,
            Nav::None,
            html! {
                div class="feed" { (list) }
                p class="state" { a href=(link) { "Back to " (name) "'s newest posts" } }
            },
        )
    };
    res.headers_mut()
        .insert(header::VARY, HeaderValue::from_static("H-Request"));
    res
}

fn follow_button(link: &str, following: bool, error: Option<&str>) -> Markup {
    html! {
        form id="follow" class="follow" method="post" action={ (link) "/follow" } h-target="#follow" h-swap="outer" {
            input type="hidden" name="follow" value=(if following { "false" } else { "true" });
            @if following {
                button class="quiet" { "Unfollow" }
            } @else {
                button class="primary" { "Follow" }
            }
            @if let Some(e) = error {
                p class="inline-error" role="alert" { (e) }
            }
        }
    }
}

fn mute_form(link: &str, name: &str, muted: bool) -> Markup {
    html! {
        form method="post" action={ (link) "/mute" } {
            input type="hidden" name="mute" value=(if muted { "false" } else { "true" });
            button class="quiet" role="menuitem" {
                @if muted { "Unmute " (name) } @else { "Mute " (name) }
            }
        }
    }
}

#[derive(Deserialize)]
pub struct FollowForm {
    follow: bool,
}

/// Follow or unfollow. helm.js gets the button in its new state; without
/// JavaScript the profile reloads.
pub async fn follow(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(f): Form<FollowForm>,
) -> Response {
    let Some(pk) = parse_person(&id) else {
        return not_found();
    };
    let link = format!("/p/{}", render::npub(&pk));
    let helm = shell::is_helm_request(&headers);
    let rx = app.core.set_following(pk, f.follow);
    let render: signer::Render = Box::new(move |app, outcome| {
        let error = match &outcome {
            Outcome::Failed(e) => Some(format!("That didn't go through. {}", sentence(e))),
            Outcome::Slow => Some("Still sending. It will finish in the background.".into()),
            _ => None,
        };
        if !helm {
            // Without JavaScript the profile reloads, saying what went wrong.
            if let Some(e) = error {
                app.flash(Flash::Error(e));
            }
            return Redirect::to(&link).into_response();
        }
        shell::fragment(follow_button(
            &link,
            app.core.is_following(&pk),
            error.as_deref(),
        ))
    });
    signer::publish(&app, rx, render).await
}

#[derive(Deserialize)]
pub struct MuteForm {
    mute: bool,
}

/// Mute or unmute, then show the profile again, since what it shows
/// depends on it.
pub async fn mute(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Form(f): Form<MuteForm>,
) -> Response {
    let Some(pk) = parse_person(&id) else {
        return not_found();
    };
    let link = format!("/p/{}", render::npub(&pk));
    let rx = app.core.set_muted(pk, f.mute);
    let mute = f.mute;
    let render: signer::Render = Box::new(move |app, outcome| {
        let name = app
            .core
            .profile_of(&pk)
            .map(|p| p.display())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| render::short_key(&pk));
        let verb = if mute { "mute" } else { "unmute" };
        match outcome {
            Outcome::Failed(e) => app.flash(Flash::Error(format!(
                "Couldn't {verb} {name}. {}",
                sentence(&e)
            ))),
            Outcome::Slow => app.flash(Flash::Ok(
                "Still sending. It will finish in the background.".into(),
            )),
            _ => {}
        }
        // The page reloads into its new state, with or without helm.js.
        shell::whole_page(Redirect::to(&link).into_response(), &link)
    });
    signer::publish(&app, rx, render).await
}

fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        shell::bare(
            "Not found",
            html! { p class="state" { "That isn't a link to a profile." } },
        ),
    )
        .into_response()
}
