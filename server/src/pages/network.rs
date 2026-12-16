//! Network (#39, desktop D83): who you follow and who you've muted, as two
//! tabs. Each row is the person, with Mute or Unmute and Unfollow beside
//! them on Following, and Unmute on Muted. There is no Followers tab
//! (D88): a follower list can't be complete, so Satori doesn't show one.
//! Muted accounts moved here from Settings.

use std::collections::HashMap;

use axum::extract::{Query, State};
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::manager::Profile;
use serde::Deserialize;

use crate::form::Form;
use crate::render;
use crate::shell::{self, Nav};
use crate::signer::{self, Outcome};
use crate::state::{Flash, Shared};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Following,
    Muted,
}

impl Tab {
    fn parse(s: Option<&str>) -> Self {
        match s {
            Some("muted") => Tab::Muted,
            _ => Tab::Following,
        }
    }
    fn key(self) -> &'static str {
        match self {
            Tab::Following => "following",
            Tab::Muted => "muted",
        }
    }
}

#[derive(Deserialize, Default)]
pub struct NetworkQuery {
    tab: Option<String>,
}

/// GET /network: the tab asked for, Following first.
pub async fn page(State(app): State<Shared>, Query(q): Query<NetworkQuery>) -> Response {
    let tab = Tab::parse(q.tab.as_deref());
    let follows = app.core.follows();
    let mutes = app.core.mutes();
    let mut people = match tab {
        Tab::Following => follows.clone(),
        Tab::Muted => mutes.clone(),
    };
    // Names from the cache; any it lacks are fetched for next time.
    let _ = app.core.ensure_profiles(people.clone());
    let profiles: HashMap<PublicKey, Profile> = people
        .iter()
        .filter_map(|pk| app.core.profile_of(pk).map(|p| (*pk, p)))
        .collect();
    people.sort_by_cached_key(|pk| render::name(pk, &profiles).to_lowercase());
    let muted: std::collections::HashSet<PublicKey> = mutes.iter().copied().collect();
    let body = html! {
        nav class="subtabs" aria-label="Network" {
            a href="/network" aria-current=[(tab == Tab::Following).then_some("page")] {
                "Following " span class="count" { (follows.len()) }
            }
            a href="/network?tab=muted" aria-current=[(tab == Tab::Muted).then_some("page")] {
                "Muted " span class="count" { (mutes.len()) }
            }
        }
        @if people.is_empty() {
            p class="state" {
                @match tab {
                    Tab::Following => "You aren't following anyone yet.",
                    Tab::Muted => "Your mute list is empty. Mute someone from the ⋮ menu on their profile.",
                }
            }
        } @else {
            ul class="people network" {
                @for pk in &people {
                    (row(pk, profiles.get(pk), tab, muted.contains(pk)))
                }
            }
        }
    };
    shell::page(&app, "Network", Nav::None, body)
}

/// One person: who they are, and what you can do from this tab.
fn row(pk: &PublicKey, profile: Option<&Profile>, tab: Tab, muted: bool) -> Markup {
    let link = format!("/p/{}", render::npub(pk));
    let name = profile
        .map(|p| p.display())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| render::short_key(pk));
    let address = profile
        .map(|p| p.nip05.trim_start_matches("_@").to_string())
        .unwrap_or_default();
    html! {
        li class="network-row" {
            a class="person" href=(link) {
                (render::avatar(Some(pk), profile, "inline"))
                span class="person-name" { (name) }
                @if !address.is_empty() { span class="person-address" { (address) } }
            }
            div class="network-actions" {
                @match tab {
                    Tab::Following => {
                        (action(pk, tab, "mute", !muted, if muted { "Unmute" } else { "Mute" }, &name))
                        (action(pk, tab, "follow", false, "Unfollow", &name))
                    }
                    Tab::Muted => {
                        (action(pk, tab, "mute", false, "Unmute", &name))
                    }
                }
            }
        }
    }
}

/// A button that sets `what` (follow or mute) to `on` for one person.
fn action(pk: &PublicKey, tab: Tab, what: &str, on: bool, label: &str, name: &str) -> Markup {
    html! {
        form method="post" action={ "/network/" (what) } {
            input type="hidden" name="who" value=(pk.to_hex());
            input type="hidden" name="on" value=(on);
            input type="hidden" name="tab" value=(tab.key());
            button class="quiet" type="submit" aria-label={ (label) " " (name) } { (label) }
        }
    }
}

#[derive(Deserialize)]
pub struct ChangeForm {
    who: String,
    on: bool,
    tab: Option<String>,
}

/// POST /network/follow.
pub async fn follow(State(app): State<Shared>, Form(f): Form<ChangeForm>) -> Response {
    change(app, f, Change::Follow).await
}

/// POST /network/mute.
pub async fn mute(State(app): State<Shared>, Form(f): Form<ChangeForm>) -> Response {
    change(app, f, Change::Mute).await
}

enum Change {
    Follow,
    Mute,
}

/// Publish the change, then show the same tab in its new state.
async fn change(app: Shared, f: ChangeForm, what: Change) -> Response {
    let back = format!("/network?tab={}", Tab::parse(f.tab.as_deref()).key());
    let Ok(pk) = PublicKey::parse(&f.who) else {
        app.flash(Flash::Error("That isn't an account.".into()));
        return shell::whole_page(Redirect::to(&back).into_response(), &back);
    };
    let name = app
        .core
        .profile_of(&pk)
        .map(|p| p.display())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| render::short_key(&pk));
    let (rx, verb) = match what {
        Change::Follow => (
            app.core.set_following(pk, f.on),
            if f.on { "follow" } else { "unfollow" },
        ),
        Change::Mute => (
            app.core.set_muted(pk, f.on),
            if f.on { "mute" } else { "unmute" },
        ),
    };
    let render: signer::Render = Box::new(move |app, outcome| {
        match outcome {
            Outcome::Failed(e) => app.flash(Flash::Error(format!(
                "Couldn't {verb} {name}. {}",
                render::sentence(&e)
            ))),
            Outcome::Slow => app.flash(Flash::Ok(
                "Still sending. It will finish in the background.".into(),
            )),
            _ => {}
        }
        shell::whole_page(Redirect::to(&back).into_response(), &back)
    });
    signer::publish(&app, rx, render).await
}
