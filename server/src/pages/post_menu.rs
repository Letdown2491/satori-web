//! The post menu (design.md, Posts: Header; desktop's post_menu.rs): one
//! menu, in Android's order, opened by the ⋮ at the end of a post's header
//! or by a right-click anywhere on the post. It holds the copies, then
//! muting (another person's post) or pinning and deleting (yours).
//!
//! Both openings load the same menu when they open, so a feed doesn't
//! carry forty copies of it. Without JavaScript the ⋮ is a `<details>`
//! whose link opens the menu as a page, each copy item opens a page with
//! the text ready to select, and the rest are plain forms.
//!
//! Also here: the chevron at the end of the buttons, which opens who
//! reacted, zapped and reposted (D147).

use std::collections::HashMap;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::manager::{EngagementDetails, MuteRule, Profile};
use serde::Deserialize;

use crate::form::Form;
use crate::pages::actions::{self, Mine, gone, key, oob, outcome_toast};
use crate::pages::compose::{At, Status};
use crate::pages::post::{self, Place, note_id};
use crate::render;
use crate::shell::{self, Icon, Nav, icon};
use crate::signer::{self, Outcome};
use crate::state::{App, Flash, Shared};

/// How long the reactions, zaps and reposts list waits for the relays.
const ENGAGEMENT_WAIT: Duration = Duration::from_secs(8);
/// The most people listed per kind in that list; the rest are counted.
const SHOWN: usize = 30;

/// The id of a post's right-click menu.
pub fn context_id(ev: &Event) -> String {
    format!("pm-{}", key(&ev.id))
}

fn menu_url(ev: &Event, place: Place) -> String {
    format!("/e/{}/menu?at={}", note_id(&ev.id), place.as_str())
}

/// The ⋮ at the end of a post's header, and the popover a right-click on
/// the post opens. Each loads the menu when it first shows.
pub fn trigger(ev: &Event, place: Place) -> Markup {
    let url = menu_url(ev, place);
    let lazy = html! {
        div class="menu" role="menu" h-get=(url) h-trigger="intersect once" h-target="this" h-swap="outer" {
            a href=(url) { "Open the post menu" }
        }
    };
    html! {
        details class="more-menu post-more" h-dismiss {
            summary aria-label="Post menu" title="More" { (icon(Icon::Dots)) }
            (lazy)
        }
        div class="context-menu" id=(context_id(ev)) popover {
            (lazy)
        }
    }
}

/// The menu's items for a post (desktop's `items`, D146).
fn menu(ev: &Event, mine: &Mine, pinned: bool, place: Place) -> Markup {
    let base = format!("/e/{}", note_id(&ev.id));
    let target = format!("#{}", actions::post_dom_id(&ev.id));
    let at = place.as_str();
    let own = mine.wrote(ev);
    let thread_muted = satori_core::filter::is_thread_muted(ev);
    let copies = [
        ("text", "Copy text", ev.content.clone()),
        ("id", "Copy post ID", satori_core::nip::nip19::entity(ev)),
        ("link", "Copy link", satori_core::nip::nip19::uri(ev)),
        ("json", "Copy JSON", ev.as_json()),
    ];
    // A pick redraws the post: a mute veils it with the reason, a pin
    // turns the item into Unpin.
    let action = |path: &str, on: Option<bool>, label: &str| {
        html! {
            form method="post" action={ (base) "/" (path) } h-target=(target) h-swap="outer" {
                input type="hidden" name="at" value=(at);
                @if let Some(on) = on { input type="hidden" name="on" value=(if on { "1" } else { "0" }); }
                button role="menuitem" { (label) }
            }
        }
    };
    html! {
        div class="menu" role="menu" {
            @for (what, label, text) in &copies {
                a role="menuitem" href={ (base) "/copy/" (what) } h-copy=(text) data-copy=(what) { (label) }
            }
            hr;
            @if thread_muted {
                (action("mute-thread", Some(false), "Unmute thread"))
            } @else {
                (action("mute-thread", Some(true), "Mute thread"))
            }
            @if own {
                @if pinned {
                    (action("pin", Some(false), "Unpin from profile"))
                } @else {
                    (action("pin", Some(true), "Pin to profile"))
                }
                // Not a menu item: choosing one closes the menu, and the
                // dialog lives inside it.
                @let dialog = render::dialog_id("delete");
                button type="button" class="danger" popovertarget=(dialog) { "Delete" }
                (render::confirm(&dialog, "Delete this post?", "Relays are asked to remove it, but some may keep a copy.", html! {
                    form method="post" action={ (base) "/delete" } h-target=(target) h-swap="outer" {
                        button type="submit" class="primary" { "Delete post" }
                    }
                }))
            } @else {
                (action("mute-author", None, "Mute author"))
                hr;
                // Desktop's long press on the bolt.
                a role="menuitem" href={ (base) "/zap" } { "Zap an amount" }
            }
        }
    }
}

#[derive(Deserialize)]
pub struct AtQuery {
    #[serde(default)]
    at: String,
}

/// GET /e/{id}/menu: the menu, as a piece for helm.js or a page.
pub async fn page(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<AtQuery>,
    headers: HeaderMap,
) -> Response {
    let Some(ev) = actions::find(&app, &id).await else {
        return gone();
    };
    let m = menu(
        &ev,
        &Mine::now(&app),
        app.core.is_pinned(&ev.id),
        Place::parse(&q.at),
    );
    actions::menu_answer(&app, &headers, "Post menu", &ev, m)
}

/// GET /e/{id}/copy/{what}: what a copy item copies, ready to select, for
/// a browser that couldn't copy it (or has no JavaScript).
pub async fn copy_page(
    State(app): State<Shared>,
    Path((id, what)): Path<(String, String)>,
) -> Response {
    let Some(ev) = actions::find(&app, &id).await else {
        return gone();
    };
    let (title, text, rows) = match what.as_str() {
        "text" => ("Post text", ev.content.clone(), 8),
        "id" => ("Post ID", satori_core::nip::nip19::entity(&ev), 3),
        "link" => ("Link", satori_core::nip::nip19::uri(&ev), 3),
        "json" => (
            "Post JSON",
            serde_json::to_string_pretty(&ev).unwrap_or_else(|_| ev.as_json()),
            16,
        ),
        _ => return gone(),
    };
    let profiles = HashMap::new();
    let body = html! {
        div class="compose-context" { (post::card(&ev, &profiles, Place::Thread, None)) }
        div class="copy-page" {
            label for="copy-text" { (title) }
            textarea id="copy-text" readonly rows=(rows) autofocus { (text) }
            p class="hint" { "Select it and copy it." }
            a href={ "/e/" (note_id(&ev.id)) } { "Back to the post" }
        }
    };
    shell::page(&app, title, Nav::None, body)
}

#[derive(Deserialize)]
pub struct PickForm {
    #[serde(default)]
    at: String,
    #[serde(default)]
    on: String,
}

/// POST /e/{id}/mute-thread: mute or unmute the post's thread.
pub async fn mute_thread(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(f): Form<PickForm>,
) -> Response {
    let Some(ev) = actions::find(&app, &id).await else {
        return gone();
    };
    let mute = f.on == "1";
    let rx = app
        .core
        .set_mute_rule(MuteRule::Thread, satori_core::filter::thread_key(&ev), mute);
    let said = if mute {
        "Thread muted. Its posts are hidden."
    } else {
        "Thread unmuted."
    };
    picked(&app, &headers, ev, &f.at, said, rx).await
}

/// POST /e/{id}/mute-author: mute the post's author.
pub async fn mute_author(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(f): Form<PickForm>,
) -> Response {
    let Some(ev) = actions::find(&app, &id).await else {
        return gone();
    };
    if Mine::now(&app).wrote(&ev) {
        return (axum::http::StatusCode::BAD_REQUEST, "That's your own post.").into_response();
    }
    let rx = app.core.set_muted(ev.pubkey, true);
    let said = "Author muted. Unmute them from their profile.";
    picked(&app, &headers, ev, &f.at, said, rx).await
}

/// POST /e/{id}/pin: pin one of your posts to your profile, or unpin it.
pub async fn pin(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(f): Form<PickForm>,
) -> Response {
    let Some(ev) = actions::find(&app, &id).await else {
        return gone();
    };
    if !Mine::now(&app).wrote(&ev) {
        return (
            axum::http::StatusCode::FORBIDDEN,
            "You can only pin your own posts.",
        )
            .into_response();
    }
    let on = f.on == "1";
    let rx = app.core.set_pinned(&ev, on);
    let said = if on {
        "Pinned to your profile."
    } else {
        "Unpinned from your profile."
    };
    picked(&app, &headers, ev, &f.at, said, rx).await
}

/// The answer to a menu pick: the post redrawn where it was, with the
/// toast saying what happened, or the post's page without JavaScript.
async fn picked(
    app: &Shared,
    headers: &HeaderMap,
    ev: Event,
    at: &str,
    said: &'static str,
    rx: satori_core::manager::PublishRx,
) -> Response {
    let helm = shell::is_helm_request(headers);
    let place = Place::parse(at);
    let profiles = profiles_for(app, &ev).await;
    let render: signer::Render = Box::new(move |app, outcome| {
        let toast = match outcome {
            Outcome::Done | Outcome::Undone => Status::Note(said.into()),
            other => outcome_toast(other)
                .unwrap_or_else(|| Status::Problem("That didn't go through.".into())),
        };
        if !helm {
            app.flash(match toast {
                Status::Note(t) => Flash::Ok(t),
                Status::Problem(t) => Flash::Error(t),
                _ => Flash::Error("That didn't go through.".into()),
            });
            return Redirect::to(&format!("/e/{}", note_id(&ev.id))).into_response();
        }
        let mine = Mine::now(app);
        shell::fragment(html! {
            (post::card(&ev, &profiles, place, Some(&mine)))
            (oob(crate::pages::compose::status_at(&toast, At::Toast)))
        })
    });
    signer::publish(app, rx, render).await
}

async fn profiles_for(app: &App, ev: &Event) -> HashMap<PublicKey, Profile> {
    let mut g = post::Gathered {
        notes: vec![ev.clone()],
        ..Default::default()
    };
    post::fill_profiles(&app.core, &mut g).await;
    g.profiles
}

// --- the chevron: who reacted, zapped and reposted (D147) -----------------

fn engagement_url(ev: &Event) -> String {
    format!("/e/{}/engagement", note_id(&ev.id))
}

/// The chevron's toggle, which goes before the buttons: a checkbox, so it
/// opens without JavaScript.
pub fn engagement_toggle(ev: &Event) -> Markup {
    let k = key(&ev.id);
    html! {
        input type="checkbox" class="engage-toggle visually-hidden" id={ "eng-" (k) }
            aria-label="Reactions, zaps and reposts";
    }
}

/// The chevron itself, at the end of the buttons.
pub fn chevron(ev: &Event) -> Markup {
    let k = key(&ev.id);
    html! {
        label class="chevron" for={ "eng-" (k) } title="Reactions, zaps and reposts" aria-hidden="true" {
            svg class="icon" viewBox="0 0 24 24" { path d="M6 9l6 6 6-6" {} }
        }
    }
}

/// The list the chevron opens, beneath the buttons. It loads when it
/// first shows.
pub fn engagement_slot(ev: &Event) -> Markup {
    let url = engagement_url(ev);
    html! {
        div class="engagement" h-get=(url) h-trigger="intersect once" h-target="this" h-swap="inner" {
            a href=(url) { "See who reacted, zapped and reposted" }
        }
    }
}

/// GET /e/{id}/engagement: the list, as a piece or a page.
pub async fn engagement(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(ev) = actions::find(&app, &id).await else {
        return gone();
    };
    let mut rx = app.core.engagement_details(&ev);
    let details = tokio::time::timeout(ENGAGEMENT_WAIT, rx.recv())
        .await
        .ok()
        .flatten();
    let list = engagement_list(details.as_ref());
    if shell::is_fragment_request(&headers) {
        return shell::fragment(list);
    }
    let profiles = profiles_for(&app, &ev).await;
    let body = html! {
        (post::card(&ev, &profiles, Place::Thread, None))
        div class="engagement page" { (list) }
    };
    shell::page(&app, "Reactions, zaps and reposts", Nav::None, body)
}

/// A count with its noun, singular or plural.
fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn engagement_list(details: Option<&EngagementDetails>) -> Markup {
    let Some(d) = details else {
        return html! { p class="quiet" { "Couldn't reach the relays. Try again in a moment." } };
    };
    if d.is_empty() {
        return html! { p class="quiet" { "No reactions, zaps or reposts yet." } };
    }
    let profiles: HashMap<PublicKey, Profile> =
        d.profiles.iter().map(|p| (p.pubkey, p.clone())).collect();
    let person = |who: Option<&PublicKey>, what: Markup| {
        html! {
            li {
                @match who {
                    Some(pk) => a href={ "/p/" (render::npub(pk)) } {
                        (render::avatar(Some(pk), profiles.get(pk), "xs"))
                        span class="who" { (render::name(pk, &profiles)) }
                    },
                    None => span { (render::avatar(None, None, "xs")) span class="who" { "Anonymous" } },
                }
                span class="what" { (what) }
            }
        }
    };
    let more = |n: usize| {
        html! { @if n > SHOWN { li class="quiet" { "and " (n - SHOWN) " more" } } }
    };
    html! {
        @if !d.reactions.is_empty() {
            section {
                h3 { (counted(d.reactions.len(), "reaction", "reactions")) }
                ul {
                    @for r in d.reactions.iter().take(SHOWN) {
                        (person(Some(&r.who), html! {
                            @match &r.emoji_url {
                                Some(url) => img class="emoji" src=(render::img_url(url, true)) alt=(r.content) {},
                                None => (if r.content == "+" { "❤️" } else { r.content.as_str() }),
                            }
                        }))
                    }
                    (more(d.reactions.len()))
                }
            }
        }
        @if !d.zaps.is_empty() {
            @let total: u64 = d.zaps.iter().map(|z| z.sats).sum();
            section {
                h3 { (counted(d.zaps.len(), "zap", "zaps")) " · " (counted(total as usize, "sat", "sats")) }
                ul {
                    @for z in d.zaps.iter().take(SHOWN) {
                        (person(z.who.as_ref(), html! { (counted(z.sats as usize, "sat", "sats")) }))
                    }
                    (more(d.zaps.len()))
                }
            }
        }
        @if !d.reposts.is_empty() {
            section {
                h3 { (counted(d.reposts.len(), "repost", "reposts")) }
                ul {
                    @for pk in d.reposts.iter().take(SHOWN) { (person(Some(pk), html! {})) }
                    (more(d.reposts.len()))
                }
            }
        }
    }
}
