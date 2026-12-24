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
use satori_core::nip::payto::PaymentTarget;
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
    // The store answers at once; a first fetch gets a short wait here,
    // and the header the posts bring back asks again.
    let targets = payment_targets(app, pk, TARGETS_FIRST).await;
    let name = render::name(&pk, &profiles);
    let link = format!("/p/{}", render::npub(&pk));
    let body = html! {
        h1 class="visually-hidden" { (name) }
        (header(app, pk, profile.as_ref(), &profiles, &targets, muted, false))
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
                        (render::skeleton("Loading posts…"))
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
    targets: &[PaymentTarget],
    muted: bool,
    late: bool,
) -> Markup {
    let me = app.core.pubkey();
    let name = render::name(&pk, profiles);
    let npub = render::npub(&pk);
    let link = format!("/p/{npub}");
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
            // Desktop's header: a large avatar beside the name, the NIP-05
            // address, and the npub to copy; the buttons on the right.
            div class="profile-head" {
                (render::avatar(Some(&pk), profile, "lg"))
                div class="profile-id" {
                    p class="profile-name" { (name) }
                    @if let Some(nip05) = profile.map(|p| p.nip05.as_str()).filter(|n| !n.is_empty()) {
                        @let verified = satori_core::nip05::verified(&pk, nip05);
                        p class={ "profile-handle" @if verified { " verified" } } {
                            @if verified { span class="tick" aria-hidden="true" { "✓ " } span class="visually-hidden" { "Verified: " } }
                            (nip05.trim_start_matches("_@"))
                        }
                    }
                    p class="profile-npub" {
                        (crate::payto::copy_line(&npub, &render::short_key(&pk), &format!("{link}/copy/npub")))
                    }
                }
                div class="profile-actions" {
                    @if me == Some(pk) {
                        a class="button" href="/profile/edit" { "Edit profile" }
                    } @else {
                        a class="button" href={ "/m/" (render::npub(&pk)) } { "Message" }
                        (follow_button(&link, app.core.is_following(&pk), None))
                        details class="more-menu" h-dismiss {
                            summary aria-label={ "More about " (name) } { "⋮" }
                            div class="menu" role="menu" {
                                a role="menuitem" href={ (link) "/vouch" } { "Vouch for " (name) "…" }
                                (mute_form(&link, &name, muted))
                            }
                        }
                    }
                }
            }
            (crate::payto::block(targets, profile.map(|p| p.lud.as_str()), &render::npub(&pk)))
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

/// How long the attestations panel waits on relays.
const ATTESTATIONS_READ: Duration = Duration::from_secs(6);
/// Rows the panel shows from your network, and from everyone else.
const NETWORK_ROWS: usize = 3;
const OTHER_ROWS: usize = 5;

/// GET /p/{id}/attestations: what people say about them (#40, desktop
/// D171), those in your network first. As a fragment it fills the
/// profile's slot; without JavaScript it is a page of its own.
pub async fn attestations_fragment(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(pk) = parse_person(&id) else {
        return not_found();
    };
    let (found, profiles) = attestations(&app, pk).await;
    let panel = attestation_panel(pk, app.core.pubkey(), &found, &profiles);
    // A boosted link targets the body and wants the whole page.
    if shell::is_fragment_request(&headers) {
        return shell::fragment(panel);
    }
    let name = render::name(&pk, &profiles);
    let body = html! {
        h1 class="page-title" { "About " (name) }
        @if found.is_empty() {
            p class="state" { "No one has said anything about " (name) " that Satori could find." }
        } @else {
            (panel)
        }
        p { a href={ "/p/" (render::npub(&pk)) } { "Back to " (name) } }
    };
    shell::page(&app, &format!("About {name}"), Nav::None, body)
}

/// The attestations about `pk`, with their issuers' profiles and theirs.
/// The core sends the store's answer first and the relays' after it: the
/// latest one in before the deadline is the one used.
async fn attestations(app: &App, pk: PublicKey) -> (Vec<Event>, HashMap<PublicKey, Profile>) {
    let mut rx = app.core.attestations_about(pk);
    let until = tokio::time::Instant::now() + ATTESTATIONS_READ;
    let (mut found, mut people) = (Vec::new(), Vec::new());
    while let Ok(Some(m)) = tokio::time::timeout_at(until, rx.recv()).await {
        if let satori_core::manager::FeedEvent::Attestations(f, p) = m {
            (found, people) = (f, p);
        }
    }
    let mut profiles: HashMap<PublicKey, Profile> =
        people.into_iter().map(|p| (p.pubkey, p)).collect();
    if let Some(p) = app.core.profile_of(&pk) {
        profiles.insert(pk, p);
    }
    (found, profiles)
}

/// The panel: a title that says what your network claims, the rows, and
/// the rest folded behind a checkbox (works without JavaScript). Unknown
/// never reads as outside, so the rest are "others". Nothing at all when
/// no one has said anything.
fn attestation_panel(
    pk: PublicKey,
    me: Option<PublicKey>,
    found: &[Event],
    profiles: &HashMap<PublicKey, Profile>,
) -> Markup {
    use satori_core::nip::attestation::{self, Vouch};
    if found.is_empty() {
        return html! { div id="attestations" {} };
    }
    // Your own word on them is its own line, first, and doesn't count
    // toward "N people in your network".
    let mine = me.and_then(|me| attestation::vouch_state(found, &me, &pk));
    let is_mine = |ev: &Event| {
        mine.is_some()
            && Some(ev.pubkey) == me
            && attestation::parse(ev)
                .and_then(|a| a.target)
                .and_then(|t| t.person())
                == Some(pk)
    };
    let (network, others): (Vec<&Event>, Vec<&Event>) = found
        .iter()
        .filter(|ev| !is_mine(ev))
        .partition(|ev| satori_core::wot::verdict(&ev.pubkey).in_network());
    let name = render::name(&pk, profiles);
    let sum = attestation::summary(network.iter().copied());
    let title = sum.title(&name);
    let row = |ev: &Event| -> Markup {
        let Some(a) = attestation::parse(ev) else {
            return html! {};
        };
        let note = satori_core::manager::plain_snippet(&a.note, 160);
        html! {
            li {
                a class="att-row" href={ "/e/" (post::note_id(&ev.id)) } {
                    span class="att-row-head" {
                        strong { (render::name(&ev.pubkey, profiles)) }
                        " "
                        span class={ "att-status-word " (crate::cards::status_class(a.status)) } { (a.label()) }
                        " "
                        span class="att-meta" { (render::age(ev.created_at)) }
                        @if let Some(l) = crate::cards::trust_label(&ev.pubkey) { " " span class="trust-chip" { (l) } }
                    }
                    @if !note.is_empty() { span class="att-row-note" { (note) } }
                }
            }
        }
    };
    let fold = format!("att-more-{}", &pk.to_hex()[..12]);
    html! {
        section id="attestations" class="att-panel" aria-label={ "Attestations about " (name) } {
            div class="att-panel-head" {
                (crate::cards::shield_plain())
                div {
                    p class="att-panel-title" { (title) }
                    p class="att-meta" { "Their claims. Satori hasn't checked them." }
                }
            }
            @if let Some(v) = mine {
                p class="att-mine" {
                    @match v {
                        Vouch::Vouch => { "You vouch for " (name) ". " }
                        Vouch::Withdraw => { "You withdrew your vouch for " (name) ". " }
                        Vouch::Compromised => { "You said " (name) "'s key was compromised. " }
                    }
                    a href={ "/p/" (render::npub(&pk)) "/vouch" } { "Change" }
                }
            }
            @if !network.is_empty() {
                ul class="att-rows" { @for ev in network.iter().take(NETWORK_ROWS) { (row(ev)) } }
            }
            @if network.len() > NETWORK_ROWS {
                p class="att-more-line" { "and " (network.len() - NETWORK_ROWS) " more from your network" }
            }
            @if !others.is_empty() {
                div class="fold att-fold" {
                    input type="checkbox" class="fold-toggle visually-hidden" id=(fold);
                    label for=(fold) class="att-more-line" {
                        @if others.len() == 1 { "1 more from someone else" } @else { (others.len()) " more from others" }
                        span class="att-show" aria-hidden="true" { "Show" }
                        span class="att-hide" aria-hidden="true" { "Hide" }
                    }
                    ul class="att-rows att-others" { @for ev in others.iter().take(OTHER_ROWS) { (row(ev)) } }
                }
            }
        }
    }
}

/// Their pinned list, then its posts: two relay reads, one after the other.
const PINNED_READ: Duration = Duration::from_secs(9);

/// `late`: this is a fragment loading into a page whose header may have
/// shown before the profile arrived, so it brings the header too.
async fn posts(app: &App, pk: PublicKey, late: bool) -> Markup {
    // The header these posts bring back asks for payment targets at the
    // same time, so it doesn't wait on them after the posts.
    let wait = if late { TARGETS_LATE } else { Duration::ZERO };
    let (mut g, mut pinned, targets) = tokio::join!(
        post::gather(app.core.profile(pk), post::RELAY_READ),
        post::gather(app.core.pinned_notes(pk), PINNED_READ),
        payment_targets(app, pk, wait)
    );
    post::fill_profiles(&app.core, &mut pinned).await;
    g.profiles.extend(pinned.profiles.clone());
    post::fill_profiles(&app.core, &mut g).await;
    let link = format!("/p/{}", render::npub(&pk));
    // The profile this read just brought back is newer than the cache's.
    let profile = g
        .profiles
        .get(&pk)
        .cloned()
        .or_else(|| app.core.profile_of(&pk));
    let mut named = g.profiles.clone();
    if let Some(p) = &profile {
        named.insert(pk, p.clone());
    }
    let muted = app.core.is_muted(&pk);
    let mine = Mine::now(app);
    html! {
        @if late && profile.is_some() {
            (header(app, pk, profile.as_ref(), &named, &targets, muted, true))
        }
        div id="posts" {
            // What people say about them (#40): asked now that their
            // newest posts are stored, so it can name them.
            div id="attestations" h-get={ (link) "/attestations" } h-trigger="load" h-target="#attestations" h-swap="outer" h-push-url="false" {
                noscript { p class="card-meta" { a href={ (link) "/attestations" } { "What people say about them" } } }
            }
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
                    (post::list(&g, &mine, None, |until| format!("{link}?until={until}")))
                }
            }
        }
    }
}

/// How long the page waits for payment targets the store doesn't hold.
const TARGETS_FIRST: Duration = Duration::from_millis(800);
/// How long the header the posts bring back waits, with a check for a
/// newer list (one edited in another app).
const TARGETS_LATE: Duration = Duration::from_secs(4);

/// Their NIP-A3 payment targets: the core's, store first. With `wait`
/// long enough, a stored list is checked against the relays once.
/// Their targets for the zap sheet: what the store has, or what the
/// relays send in the header's first wait.
pub async fn payment_targets_now(app: &App, pk: PublicKey) -> Vec<PaymentTarget> {
    payment_targets(app, pk, TARGETS_FIRST).await
}

async fn payment_targets(app: &App, pk: PublicKey, wait: Duration) -> Vec<PaymentTarget> {
    if wait.is_zero() {
        return Vec::new();
    }
    let stop = tokio::time::Instant::now() + wait;
    let found = tokio::time::timeout_at(stop, app.core.payment_targets(pk))
        .await
        .unwrap_or_default();
    if wait < TARGETS_LATE || found.is_empty() {
        return found;
    }
    match tokio::time::timeout_at(stop, app.core.refresh_payment_targets(pk)).await {
        Ok(Some(newer)) => newer,
        _ => found,
    }
}

/// GET /p/{id}/copy/{npub|zap}: what a copy line copies, ready to select,
/// for a browser that couldn't copy it.
pub async fn copy_page(
    State(app): State<Shared>,
    Path((id, what)): Path<(String, String)>,
) -> Response {
    let Some(pk) = parse_person(&id) else {
        return not_found();
    };
    let (title, text) = match what.as_str() {
        "npub" => ("Public key", render::npub(&pk)),
        "zap" => match app
            .core
            .profile_of(&pk)
            .map(|p| p.lud)
            .filter(|l| !l.is_empty())
        {
            Some(lud) => ("Zap address", lud),
            None => return not_found(),
        },
        _ => return not_found(),
    };
    let body = html! {
        div class="copy-page" {
            label for="copy-text" { (title) }
            textarea id="copy-text" readonly rows="3" autofocus { (text) }
            p class="hint" { "Select it and copy it." }
            a href={ "/p/" (render::npub(&pk)) } { "Back to the profile" }
        }
    };
    shell::page(&app, title, Nav::None, body)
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
            (post::list(&g, &mine, None, |u| format!("{link}?until={u}")))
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

#[derive(Deserialize, Default)]
pub struct VouchQuery {
    /// Show the step that confirms a compromised-key claim.
    #[serde(default)]
    compromised: bool,
}

/// GET /p/{id}/vouch: vouch for someone, withdraw it, or say their key
/// was compromised (#148). A plain form, so it works without JavaScript;
/// the compromised claim has its own confirming step, since it's public
/// and apps like Nevermore warn the person's followers.
pub async fn vouch_page(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<VouchQuery>,
) -> Response {
    use satori_core::nip::attestation::{self, Vouch};
    let Some(pk) = parse_person(&id) else {
        return not_found();
    };
    let Some(me) = app.core.pubkey() else {
        return Redirect::to("/").into_response();
    };
    let link = format!("/p/{}", render::npub(&pk));
    if me == pk {
        return Redirect::to(&link).into_response();
    }
    let (found, profiles) = attestations(&app, pk).await;
    let name = render::name(&pk, &profiles);
    let current = attestation::vouch_state(&found, &me, &pk);
    let (title, hint, placeholder) = if q.compromised {
        (
            format!("Say that {name}'s key was compromised?"),
            "This is public, and apps like Nevermore warn the people who follow them. Only say it if you know.",
            "What happened (optional)",
        )
    } else {
        match current {
            Some(Vouch::Vouch) => (
                format!("Change your vouch for {name}"),
                "Everyone who saw your vouch will see the change.",
                "Why, for example: they lost their key (optional)",
            ),
            Some(Vouch::Compromised) => (
                format!("You said {name}'s key was compromised"),
                "You can take that back, or vouch for them again.",
                "Why (optional)",
            ),
            _ => (
                format!("Vouch for {name}"),
                "Your vouch is public. You can withdraw it at any time.",
                "Why you vouch for them (optional)",
            ),
        }
    };
    let body = html! {
        form class="edit-profile vouch-form" method="post" action={ (link) "/vouch" } {
            h1 class="page-title" { (title) }
            p class="hint" { (hint) }
            div class="edit-field" {
                label for="vouch-reason" { "Reason" }
                textarea id="vouch-reason" name="reason" rows="3" placeholder=(placeholder) {}
            }
            div class="edit-buttons" {
                @if q.compromised {
                    a class="button" href={ (link) "/vouch" } { "Back" }
                    button type="submit" class="primary" name="vouch" value="compromised" { "Their key was compromised" }
                } @else {
                    a class="button" href=(link) { "Cancel" }
                    @match current {
                        Some(Vouch::Vouch) => {
                            button type="submit" class="primary" name="vouch" value="withdraw" { "Withdraw vouch" }
                        }
                        Some(Vouch::Compromised) => {
                            button type="submit" name="vouch" value="withdraw" { "Take it back" }
                            button type="submit" class="primary" name="vouch" value="vouch" { "Vouch" }
                        }
                        _ => {
                            button type="submit" class="primary" name="vouch" value="vouch" { "Vouch" }
                        }
                    }
                }
            }
            @if !q.compromised && current != Some(Vouch::Compromised) {
                p class="hint vouch-other" {
                    a href={ (link) "/vouch?compromised=true" } { "Was their key compromised?" }
                }
            }
        }
    };
    shell::page(&app, &title, Nav::None, body)
}

#[derive(Deserialize)]
pub struct VouchForm {
    vouch: String,
    #[serde(default)]
    reason: String,
}

/// POST /p/{id}/vouch: publish it, then back to the profile.
pub async fn vouch(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Form(f): Form<VouchForm>,
) -> Response {
    use satori_core::nip::attestation::Vouch;
    let Some(pk) = parse_person(&id) else {
        return not_found();
    };
    let link = format!("/p/{}", render::npub(&pk));
    let vouch = match f.vouch.as_str() {
        "vouch" => Vouch::Vouch,
        "withdraw" => Vouch::Withdraw,
        "compromised" => Vouch::Compromised,
        _ => return Redirect::to(&format!("{link}/vouch")).into_response(),
    };
    let rx = app.core.set_vouch(pk, vouch, &f.reason);
    let render: signer::Render = Box::new(move |app, outcome| {
        match outcome {
            Outcome::Failed(e) => app.flash(Flash::Error(format!(
                "That didn't go through. {}",
                sentence(&e)
            ))),
            Outcome::Slow => app.flash(Flash::Ok(
                "Still sending. It will finish in the background.".into(),
            )),
            _ => app.flash(Flash::Ok(
                match vouch {
                    Vouch::Vouch => "Your vouch is published.",
                    Vouch::Withdraw => "Withdrawn.",
                    Vouch::Compromised => "Published: you said their key was compromised.",
                }
                .into(),
            )),
        }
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
