//! Relays you can read directly (#14): "Browse a relay" lists the ones
//! you starred and your own, and takes any address; a relay's page shows
//! what it says about itself (NIP-11: name, description, whether it wants a
//! sign-in or payment) above its own timeline, every kind Satori shows,
//! older posts loading as you scroll. The star keeps a relay on the list
//! (this server only).
//!
//! A relay's name and description are its own words; the core cleans them
//! (nip11.rs), and the address always shows beside the name, so a relay
//! can't pass itself off as another.

use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use satori_core::manager::Core;
use satori_core::nip11::RelayInfo;
use serde::Deserialize;

use crate::form::Form;
use crate::pages::actions::Mine;
use crate::pages::post;
use crate::shell::{self, Nav};
use crate::state::{App, Flash, Shared};

/// How long a page waits for relays to describe themselves. One that
/// answers later is named next time.
const INFO_WAIT: Duration = Duration::from_millis(1500);
/// How long a relay's first page waits.
const DEADLINE: Duration = Duration::from_secs(6);

/// A relay address as typed, made whole: `wss://` assumed, the host
/// lowercased, no trailing slash. Only ws and wss, with a host.
pub fn relay_url(input: &str) -> Option<String> {
    let s = input.trim();
    let s = if s.contains("://") {
        s.to_string()
    } else {
        format!("wss://{s}")
    };
    let url = nostr::prelude::Url::parse(&s).ok()?;
    if !matches!(url.scheme(), "ws" | "wss") || url.host_str().is_none_or(str::is_empty) {
        return None;
    }
    Some(url.as_str().trim_end_matches('/').to_string())
}

/// The host, for showing beside a relay's own name.
fn host(url: &str) -> String {
    nostr::prelude::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| url.to_string())
}

fn relay_link(url: &str) -> String {
    format!("/relay?r={}", urlencode(url))
}

async fn infos(app: &App, urls: Vec<String>) -> Vec<RelayInfo> {
    let mut rx = app.core.relay_infos(urls.clone(), INFO_WAIT);
    match tokio::time::timeout(INFO_WAIT + Duration::from_millis(500), rx.recv()).await {
        Ok(Some(infos)) => infos,
        _ => urls
            .into_iter()
            .map(|url| RelayInfo {
                url,
                ..Default::default()
            })
            .collect(),
    }
}

fn starred(url: &str) -> bool {
    let key = satori_core::outbox::relay_key(url);
    Core::relay_favorites()
        .iter()
        .any(|u| satori_core::outbox::relay_key(u) == key)
}

/// The star: a form, so it works without JavaScript.
fn star(url: &str, on: bool, back: &str) -> Markup {
    html! {
        form method="post" action="/relay/star" class="star-form" {
            input type="hidden" name="r" value=(url);
            input type="hidden" name="on" value=(!on);
            input type="hidden" name="back" value=(back);
            @if on {
                button class="quiet star on" aria-pressed="true" aria-label={ "Unstar " (host(url)) } { "★ Starred" }
            } @else {
                button class="quiet star" aria-pressed="false" aria-label={ "Star " (host(url)) } { "☆ Star" }
            }
        }
    }
}

/// GET /relays: Browse a relay.
pub async fn browse(State(app): State<Shared>) -> Response {
    let favorites = Core::relay_favorites();
    let (read, write) = app.core.current_relays();
    let mut mine: Vec<String> = Vec::new();
    for u in read.into_iter().chain(write) {
        if let Some(u) = relay_url(&u)
            && !mine.contains(&u)
            && !favorites
                .iter()
                .any(|f| satori_core::outbox::relay_key(f) == satori_core::outbox::relay_key(&u))
        {
            mine.push(u);
        }
    }
    let all = infos(&app, favorites.iter().chain(mine.iter()).cloned().collect()).await;
    let info_of = |u: &str| all.iter().find(|i| i.url == u).cloned().unwrap_or_default();
    let row = |u: &str, on: bool| {
        let i = info_of(u);
        html! {
            li class="relay-row" {
                a href=(relay_link(u)) {
                    span class="relay-name" { (i.name.clone().unwrap_or_else(|| host(u))) }
                    span class="relay-address" { (u) }
                }
                (star(u, on, "/relays"))
            }
        }
    };
    let body = html! {
        form class="search-form" method="get" action="/relay" {
            label for="relay-r" class="visually-hidden" { "Relay address" }
            input id="relay-r" type="text" name="r" required autocomplete="off" inputmode="url"
                placeholder="wss://relay.example.com";
            button type="submit" { "Browse" }
        }
        section aria-labelledby="starred" {
            h2 id="starred" class="settings-group" { "Starred" }
            @if favorites.is_empty() {
                p class="settings-hint pad" { "Star a relay to keep it here." }
            } @else {
                ul class="relays" { @for u in &favorites { (row(u, true)) } }
            }
        }
        @if !mine.is_empty() {
            section aria-labelledby="yours" {
                h2 id="yours" class="settings-group" { "Your relays" }
                ul class="relays" { @for u in &mine { (row(u, false)) } }
            }
        }
    };
    shell::page(&app, "Browse a relay", Nav::Search, body)
}

#[derive(Deserialize)]
pub struct RelayQuery {
    #[serde(default)]
    r: String,
    until: Option<u64>,
    seen: Option<String>,
}

/// GET /relay?r=: one relay's page, or with `until` its next page down.
pub async fn page(
    State(app): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<RelayQuery>,
) -> Response {
    let Some(url) = relay_url(&q.r) else {
        app.flash(Flash::Error(
            "That isn't a relay address. Relay addresses start with wss://.".into(),
        ));
        return shell::whole_page(Redirect::to("/relays").into_response(), "/relays");
    };
    // The core reads relays you haven't added only at public wss://
    // addresses (net_guard.rs); say so rather than showing an empty page.
    let key = satori_core::outbox::relay_key(&url);
    let yours = app
        .core
        .current_relays()
        .0
        .iter()
        .any(|u| satori_core::outbox::relay_key(u) == key);
    if !yours && !satori_core::net_guard::routable_relay(&url) {
        let body = html! {
            div class="notice error" role="alert" {
                p { "Satori can't read " (url) "." }
                p class="detail" { "Relays you haven't added are read only at wss:// addresses on the open internet." }
                a class="button" href="/relays" { "Browse another relay" }
            }
        };
        return shell::page(&app, &host(&url), Nav::Search, body);
    }
    let older = |until: u64| format!("{}&until={until}", relay_link(&url));
    let deadline = if q.until.is_some() {
        post::RELAY_READ
    } else {
        DEADLINE
    };
    let mut g = post::gather(app.core.relay_feed(url.clone(), q.until), deadline).await;
    post::drop_seen(&mut g, q.seen.as_deref());
    post::fill_profiles(&app.core, &mut g).await;
    if g.has_more.is_none() && g.failed.is_none() {
        g.failed = Some("The relay didn't answer in time.".into());
    }
    let mine = Mine::now(&app);
    let retry = match q.until {
        Some(u) => format!("{}&seen={}", older(u), q.seen.as_deref().unwrap_or("")),
        None => relay_link(&url),
    };
    let list = html! {
        @if let Some(e) = &g.failed {
            div class="notice error" role="alert" id="more" {
                p { @if q.until.is_some() { "Couldn't load older posts." } @else { "Couldn't read this relay." } }
                p class="detail" { (e) }
                a class="button" href=(retry) { "Retry" }
            }
        } @else if g.notes.is_empty() && q.until.is_none() {
            p class="state" { "This relay has no posts Satori can show." }
        } @else {
            (post::list(&g, &mine, None, older))
        }
    };
    if q.until.is_some() && shell::is_fragment_request(&headers) {
        let mut res = shell::fragment(list);
        res.headers_mut()
            .insert(header::VARY, HeaderValue::from_static("H-Request"));
        return res;
    }
    let info = infos(&app, vec![url.clone()])
        .await
        .pop()
        .unwrap_or_default();
    let name = info.name.clone().unwrap_or_else(|| host(&url));
    let body = html! {
        @if q.until.is_none() {
            section class="relay-head" aria-label="About this relay" {
                div class="relay-title" {
                    div {
                        h2 { (name) }
                        p class="relay-address" { (url) }
                    }
                    (star(&url, starred(&url), &relay_link(&url)))
                }
                @if let Some(d) = &info.description { p class="relay-about" { (d) } }
                @if info.auth == Some(true) || info.payment == Some(true) {
                    p class="relay-needs" {
                        @if info.auth == Some(true) { span class="chip" { "Asks you to sign in" } }
                        @if info.payment == Some(true) { span class="chip" { "Paid" } }
                    }
                }
            }
        }
        div class="feed" { (list) }
        @if q.until.is_some() {
            p class="state" { a href=(relay_link(&url)) { "Back to the newest posts" } }
        }
    };
    let mut res = shell::page(&app, &name, Nav::Search, body);
    res.headers_mut()
        .insert(header::VARY, HeaderValue::from_static("H-Request"));
    res
}

#[derive(Deserialize)]
pub struct StarForm {
    r: String,
    on: bool,
    #[serde(default)]
    back: String,
}

/// POST /relay/star: star or unstar, then back where it was.
pub async fn star_relay(State(app): State<Shared>, Form(f): Form<StarForm>) -> Response {
    let back = if f.back.starts_with('/') && !f.back.starts_with("//") {
        f.back
    } else {
        "/relays".to_string()
    };
    match relay_url(&f.r) {
        Some(url) => {
            Core::set_relay_favorite(&url, f.on);
        }
        None => app.flash(Flash::Error("That isn't a relay address.".into())),
    }
    shell::whole_page(Redirect::to(&back).into_response(), &back)
}

pub(crate) fn urlencode(s: &str) -> String {
    serde_urlencoded::to_string([("", s)])
        .map(|e| e[1..].to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relay_address_is_made_whole() {
        assert_eq!(
            relay_url("Relay.Example.com/").as_deref(),
            Some("wss://relay.example.com")
        );
        assert_eq!(
            relay_url(" ws://relay:7777 ").as_deref(),
            Some("ws://relay:7777")
        );
        assert_eq!(
            relay_url("wss://r.example/inbox").as_deref(),
            Some("wss://r.example/inbox")
        );
        assert_eq!(relay_url("https://r.example"), None);
        assert_eq!(relay_url("wss://"), None);
    }
}
