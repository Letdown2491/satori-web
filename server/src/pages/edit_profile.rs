//! Edit profile (desktop's views/edit_profile.rs): picture, banner, name,
//! display name, about, website and NIP-05, from your own kind 0. Fields
//! another app added survive the save (the core merges the patch).

use std::time::Duration;

use axum::extract::State;
use axum::response::{IntoResponse, Redirect, Response};
use maud::html;
use satori_core::manager::ProfileEdit;
use serde::Deserialize;

use crate::form::Form;
use crate::render::{self, sentence};
use crate::shell::{self, Nav};
use crate::signer::{self, Outcome};
use crate::state::{App, Flash, Shared};

/// How long the page waits for your kind 0 from the store.
const PREFILL: Duration = Duration::from_secs(2);

/// The fields, in the order the page asks for them: the key in kind 0,
/// its label, and a hint.
const FIELDS: &[(&str, &str, &str)] = &[
    ("picture", "Picture", "A link to an image"),
    ("banner", "Banner", "A link to a wide image"),
    ("name", "Name", "Your handle, without spaces"),
    ("display_name", "Display name", "The name people see"),
    ("about", "About", ""),
    ("website", "Website", ""),
    ("nip05", "NIP-05", "name@domain, checked against the domain"),
];

#[derive(Deserialize, Default)]
pub struct EditForm {
    #[serde(default)]
    picture: String,
    #[serde(default)]
    banner: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    about: String,
    #[serde(default)]
    website: String,
    #[serde(default)]
    nip05: String,
}

impl EditForm {
    fn get(&self, key: &str) -> &str {
        match key {
            "picture" => &self.picture,
            "banner" => &self.banner,
            "name" => &self.name,
            "display_name" => &self.display_name,
            "about" => &self.about,
            "website" => &self.website,
            _ => &self.nip05,
        }
    }

    /// Every field, trimmed: an empty one removes its key.
    fn patch(&self) -> ProfileEdit {
        let v = |s: &str| Some(s.trim().to_string());
        ProfileEdit {
            name: v(&self.name),
            display_name: v(&self.display_name),
            about: v(&self.about),
            picture: v(&self.picture),
            banner: v(&self.banner),
            website: v(&self.website),
            nip05: v(&self.nip05),
        }
    }
}

/// Your kind 0 as the fields see it.
async fn current(app: &App) -> EditForm {
    let mut rx = app.core.own_metadata();
    let raw = tokio::time::timeout(PREFILL, rx.recv())
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    EditForm {
        picture: s("picture"),
        banner: s("banner"),
        name: s("name"),
        display_name: s("display_name"),
        about: s("about"),
        website: s("website"),
        nip05: s("nip05"),
    }
}

fn form(app: &App, values: &EditForm, error: Option<&str>) -> Response {
    let me = app.core.pubkey();
    let back = me
        .map(|pk| format!("/p/{}", render::npub(&pk)))
        .unwrap_or_else(|| "/".into());
    let body = html! {
        form class="edit-profile" method="post" action="/profile/edit" {
            @if let Some(e) = error {
                p class="notice error" role="alert" { (e) }
            }
            @for (key, label, hint) in FIELDS {
                @let id = format!("edit-{key}");
                @let hint_id = format!("{id}-hint");
                div class="edit-field" {
                    label for=(id) { (label) }
                    @if *key == "about" {
                        textarea id=(id) name=(key) rows="4" { (values.get(key)) }
                    } @else {
                        input id=(id) name=(key) value=(values.get(key))
                            type=(if matches!(*key, "picture" | "banner" | "website") { "url" } else { "text" })
                            aria-describedby=[(!hint.is_empty()).then_some(&hint_id)];
                    }
                    @if !hint.is_empty() { p class="hint" id=(hint_id) { (hint) } }
                }
            }
            div class="edit-buttons" {
                a class="button" href=(back) { "Cancel" }
                button type="submit" class="primary" { "Save" }
            }
        }
    };
    shell::page(app, "Edit profile", Nav::None, body)
}

/// GET /profile/edit
pub async fn page(State(app): State<Shared>) -> Response {
    let values = current(&app).await;
    form(&app, &values, None)
}

/// POST /profile/edit: publish the new kind 0, then back to your profile.
pub async fn save(State(app): State<Shared>, Form(f): Form<EditForm>) -> Response {
    let Some(me) = app.core.pubkey() else {
        return Redirect::to("/").into_response();
    };
    let link = format!("/p/{}", render::npub(&me));
    let rx = app.core.set_profile(f.patch());
    let render: signer::Render = Box::new(move |app, outcome| match outcome {
        Outcome::Failed(e) => {
            let error = format!("Your profile didn't go out. {}", sentence(&e));
            shell::whole_page(form(app, &f, Some(&error)), "/profile/edit")
        }
        Outcome::Slow => {
            app.flash(Flash::Ok(
                "Still saving your profile. It will finish in the background.".into(),
            ));
            shell::whole_page(Redirect::to(&link).into_response(), &link)
        }
        _ => {
            app.flash(Flash::Ok("Profile saved.".into()));
            shell::whole_page(Redirect::to(&link).into_response(), &link)
        }
    });
    signer::publish(&app, rx, render).await
}
