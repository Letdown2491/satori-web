//! Signing in (#4): a NIP-07 extension through hext.js, a pasted
//! `bunker://` link, or a `nostrconnect://` QR code for the signer app to
//! scan. The bunker and QR ways work with JavaScript off: while the signer
//! app waits for the user, the page reloads itself every few seconds.

use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{Form, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::browser_signer::BrowserSigner;
use satori_core::error::LoginError;
use satori_core::manager::{ConnectEvent, ConnectRx};
use serde::Deserialize;

use crate::pages::home;
use crate::shell;
use crate::signer::{self, Flow, Step};
use crate::state::{App, Shared};

/// The relay a `nostrconnect://` code is advertised on (satori-desktop D17).
const NOSTRCONNECT_RELAY: &str = "wss://relay.nip46.com";
const CHALLENGE_TTL: Duration = Duration::from_secs(300);
/// How long one check of a waiting sign-in lasts before the page reloads.
const WAIT_SLICE: Duration = Duration::from_millis(2500);

/// A sign-in waiting for the user's signer app.
pub struct Waiting {
    pub rx: ConnectRx,
    /// The `nostrconnect://` code to show.
    pub uri: Option<String>,
    /// A page the signer asks the user to open (NIP-46 `auth_url`).
    pub auth_url: Option<String>,
}

static CHALLENGES: std::sync::Mutex<Vec<(String, Instant)>> = std::sync::Mutex::new(Vec::new());

// --- pages -------------------------------------------------------------------

pub async fn page(State(app): State<Shared>, headers: axum::http::HeaderMap) -> Response {
    let session = app.sessions.valid(&headers);
    if app.core.pubkey().is_some() && session {
        return Redirect::to("/").into_response();
    }
    if session {
        // Signed in with an extension before the server restarted.
        return shell::bare("Sign in", form(Some(RESTARTED)));
    }
    shell::bare("Sign in", form(None))
}

const RESTARTED: &str = "Satori restarted, so your browser extension needs to sign you in again.";

fn form(error: Option<&str>) -> Markup {
    html! {
        main class="signin" {
            h1 { "Satori" }
            p { "Sign in with a Nostr signer. Your key never touches Satori." }
            @if let Some(e) = error {
                p class="notice error" role="alert" { (e) }
            }
            div data-nip07-only {
                form action="/login/nip07" method="post" h-post {
                    button class="primary" type="submit" { "Sign in with your extension" }
                }
                p class="or" { "or" }
            }
            form action="/login" method="post" h-post {
                label for="uri" { "Paste a bunker link from your signer app" }
                input id="uri" name="uri" type="text" placeholder="bunker://…" autocomplete="off" spellcheck="false" required;
                button type="submit" { "Connect" }
            }
            form action="/login/connect" method="post" h-post {
                button class="quiet" type="submit" { "Show a code for your signer app to scan" }
            }
            p class="small muted" {
                "New to Nostr? Get a signer first: Alby (a browser extension), or Amber (Android)."
            }
        }
    }
}

/// While a sign-in waits on the signer app, the page checks back: with
/// JavaScript off, a refresh in the head; with it on, a helm.js poll that
/// swaps in the next state (a refresh in swapped-in markup never runs).
pub fn waiting_page(uri: Option<&str>, auth_url: Option<&str>) -> Response {
    let refresh = html! { noscript { meta http-equiv="refresh" content="3;url=/login/wait"; } };
    let body = html! {
        div h-get="/login/wait" h-trigger="every 3s" h-target="body" h-select="body" h-swap="inner" h-push-url="false" {}
        main class="signin" {
            h1 { "Satori" }
            @if let Some(uri) = uri {
                p { "Scan this code with your signer app, then approve the connection." }
                div class="qr" role="img" aria-label="Connection code" { (shell::qr_svg(uri)) }
                details {
                    summary class="small muted" { "Copy the link instead" }
                    p { code { (uri) } }
                }
            } @else if let Some(url) = auth_url {
                p { "Your signer needs you to approve this connection." }
                a class="button primary" href=(url) target="_blank" rel="noopener noreferrer" { "Open your signer to approve" }
            } @else {
                p { "Waiting for your signer. Approve the connection in your signer app." }
            }
            form action="/login/cancel" method="post" {
                button class="quiet" type="submit" { "Cancel" }
            }
        }
    };
    shell::bare_with("Waiting for your signer", Some(refresh), body)
}

pub fn still_waiting() -> Response {
    waiting_page(None, None)
}

// --- the bunker link ---------------------------------------------------------

#[derive(Deserialize)]
pub struct BunkerForm {
    uri: String,
}

pub async fn bunker(State(app): State<Shared>, Form(f): Form<BunkerForm>) -> Response {
    let uri = f.uri.trim().to_owned();
    if !uri.starts_with("bunker://") {
        return shell::bare(
            "Sign in",
            form(Some("That isn't a bunker link. It starts with bunker://.")),
        );
    }
    signer::drive(&app, Flow::Connect(app.core.connect_bunker(uri), false)).await
}

// --- the QR code -------------------------------------------------------------

pub async fn nostrconnect(State(app): State<Shared>) -> Response {
    let mut rx = app.core.connect_nostrconnect(NOSTRCONNECT_RELAY.to_owned());
    // The code comes first; approval comes when the user scans it.
    loop {
        match tokio::time::timeout(Duration::from_secs(10), rx.recv()).await {
            Ok(Some(ConnectEvent::Uri(uri))) => {
                let page = waiting_page(Some(&uri), None);
                *app.signer.waiting_login.lock().await = Some(Waiting {
                    rx,
                    uri: Some(uri),
                    auth_url: None,
                });
                return page;
            }
            Ok(Some(ConnectEvent::Waiting)) => continue,
            Ok(Some(ConnectEvent::Failed(e))) => {
                return shell::bare("Sign in", form(Some(&format!("Couldn't make a code. {e}"))));
            }
            _ => return shell::bare("Sign in", form(Some("Couldn't make a code. Try again."))),
        }
    }
}

/// Check on a waiting sign-in for a moment, then show where it stands.
/// The lock is held for the whole check, so a refresh and a poll that
/// overlap take turns instead of one finding nothing.
pub async fn wait(State(app): State<Shared>) -> Response {
    let mut guard = app.signer.waiting_login.lock().await;
    let Some(w) = guard.as_mut() else {
        drop(guard);
        return Redirect::to(if app.core.pubkey().is_some() {
            "/"
        } else {
            "/login"
        })
        .into_response();
    };
    let stop = tokio::time::sleep(WAIT_SLICE);
    tokio::pin!(stop);
    loop {
        tokio::select! {
            ev = w.rx.recv() => match connect_step(ev) {
                Some(Step::Done(res)) => {
                    *guard = None;
                    return res;
                }
                Some(Step::SignedIn(pk)) => {
                    *guard = None;
                    drop(guard);
                    return signed_in(&app, pk, false).await;
                }
                Some(Step::Wait { uri, auth_url }) => {
                    if uri.is_some() { w.uri = uri; }
                    if auth_url.is_some() { w.auth_url = auth_url; }
                }
                None => {}
            },
            _ = &mut stop => break,
        }
    }
    waiting_page(w.uri.as_deref(), w.auth_url.as_deref())
}

pub async fn cancel(State(app): State<Shared>) -> Response {
    app.core.cancel_login();
    *app.signer.waiting_login.lock().await = None;
    Redirect::to("/login").into_response()
}

/// What a sign-in event means for the page.
pub fn connect_step(ev: Option<ConnectEvent>) -> Option<Step> {
    match ev {
        Some(ConnectEvent::Approved(pk)) => Some(Step::SignedIn(pk)),
        Some(ConnectEvent::AuthUrl(url)) => Some(Step::Wait {
            uri: None,
            auth_url: Some(url),
        }),
        Some(ConnectEvent::Uri(uri)) => Some(Step::Wait {
            uri: Some(uri),
            auth_url: None,
        }),
        Some(ConnectEvent::Failed(e)) if e == LoginError::NotAllowed.to_string() => {
            Some(Step::Done(shell::bare("Sign in", form(Some(NOT_OWNER)))))
        }
        Some(ConnectEvent::Failed(e)) => Some(Step::Done(shell::bare(
            "Sign in",
            form(Some(&format!("Couldn't sign in. {e}"))),
        ))),
        Some(ConnectEvent::RelayScreened(_)) => Some(Step::Done(shell::bare(
            "Sign in",
            form(Some(
                "That bunker link uses a relay on a private network, which Satori doesn't connect to.",
            )),
        ))),
        Some(ConnectEvent::Waiting) => None,
        None => Some(Step::Done(shell::bare(
            "Sign in",
            form(Some("The sign-in stopped. Try again.")),
        ))),
    }
}

// --- the extension -----------------------------------------------------------

/// Ask the extension to sign a single-use challenge, as 0.7 does: the
/// signature proves the key, then the Browser signer takes over.
pub async fn nip07(State(_app): State<Shared>) -> Response {
    let nonce = format!("{:032x}", rand::random::<u128>());
    {
        let mut c = CHALLENGES.lock().unwrap();
        c.retain(|(_, at)| at.elapsed() < CHALLENGE_TTL);
        c.push((nonce.clone(), Instant::now()));
    }
    let template = serde_json::json!({
        "kind": 27235,
        "created_at": Timestamp::now().as_secs(),
        "tags": [["u", "/login/nip07/verify"], ["method", "POST"], ["challenge", nonce]],
        "content": "",
    });
    signer::sign_request("/login/nip07/verify", "sign_event", &template)
}

fn take_challenge(nonce: &str) -> bool {
    let mut c = CHALLENGES.lock().unwrap();
    match c.iter().position(|(n, _)| n == nonce) {
        Some(i) => c.swap_remove(i).1.elapsed() < CHALLENGE_TTL,
        None => false,
    }
}

pub async fn nip07_verify(State(app): State<Shared>, body: Bytes) -> Response {
    let refuse = |msg: &str| shell::bare("Sign in", form(Some(msg)));
    let Ok(ev) = Event::from_json(&body) else {
        return refuse("The extension didn't send a signed sign-in. Try again.");
    };
    let live = ev
        .tags
        .iter()
        .find(|t| t.kind() == "challenge")
        .and_then(|t| t.content())
        .is_some_and(take_challenge);
    let fresh =
        Timestamp::now().as_secs().abs_diff(ev.created_at.as_secs()) <= CHALLENGE_TTL.as_secs();
    if ev.kind != Kind::Custom(27235) || ev.verify().is_err() || !live || !fresh {
        return refuse("Couldn't check the extension's signature. Try again.");
    }
    if !app.owner.admit(&ev.pubkey) {
        return refuse(NOT_OWNER);
    }
    let (signer, requests) = BrowserSigner::new(ev.pubkey);
    let signer = std::sync::Arc::new(signer);
    app.signer
        .link(std::sync::Arc::clone(&signer), requests)
        .await;
    signer::drive(&app, Flow::Connect(app.core.sign_in_browser(signer), true)).await
}

const NOT_OWNER: &str =
    "This Satori belongs to another account. Sign in with that account, or ask whoever runs it.";

// --- signed in ---------------------------------------------------------------

/// The account is signed in to the core: check it may use this server,
/// start the browser's session and show Home. The whole page is swapped in
/// with the headers 0.7 uses (`LAND_ON_FEED`): hext.js posts with fetch,
/// which follows a redirect without changing the page. Without JavaScript
/// the browser shows the page as it is.
pub async fn signed_in(app: &App, pk: PublicKey, browser: bool) -> Response {
    // The core's gate already refused anyone else; this is the backstop.
    if !app.owner.admit(&pk) {
        app.core.logout();
        app.signer.unlink().await;
        return shell::bare("Sign in", form(Some(NOT_OWNER)));
    }
    // A bunker signs now, so the browser no longer does.
    if !browser {
        app.signer.unlink().await;
    }
    let cookie = app.sessions.start();
    let mut res = home::render(app).await;
    let h = res.headers_mut();
    h.insert(header::SET_COOKIE, cookie);
    h.insert("H-Push-Url", HeaderValue::from_static("/"));
    h.insert("H-Retarget", HeaderValue::from_static("body"));
    h.insert("H-Reselect", HeaderValue::from_static("body"));
    h.insert("H-Reswap", HeaderValue::from_static("inner"));
    res
}

pub async fn logout(State(app): State<Shared>) -> Response {
    app.core.logout();
    app.signer.unlink().await;
    let cookie = app.sessions.end_all();
    let mut res = Redirect::to("/login").into_response();
    res.headers_mut().insert(header::SET_COOKIE, cookie);
    res
}
