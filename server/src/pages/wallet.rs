//! The wallet (#17): a Nostr Wallet Connect connection, through the
//! core's payer, as desktop's Wallet pane. Paste the connection string
//! your wallet app shows; zaps then pay through it.
//!
//! The connection secret goes to the core's secret store and never comes
//! back into a page. While a connection waits for "Allow & retry" (a
//! wallet relay on a private network), the string is held in memory only.

use std::time::Duration;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use satori_core::wallet::{Status, WalletEvent};
use serde::Deserialize;

use crate::form::Form;
use crate::shell::{self, Nav};
use crate::state::{App, Flash, Shared};

/// How long a connect waits for the wallet before the page shows what's
/// happening and checks back.
const CONNECT_WAIT: Duration = Duration::from_secs(12);

/// A connection waiting on your consent for its private relays.
#[derive(Default)]
pub struct Pending {
    uri: Option<String>,
    hosts: Vec<String>,
    notice: String,
    error: Option<String>,
}

fn sats(msat: u64) -> String {
    let n = (msat / 1000).to_string();
    let mut out = String::new();
    for (i, c) in n.chars().enumerate() {
        if i > 0 && (n.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Where the section sits, so a change made without JavaScript comes
/// back to the same page.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum From {
    Wallet,
    Settings,
}

/// The wallet section: how it stands, and what you can do.
pub fn section(app: &App, from: From) -> Markup {
    let back =
        html! { @if from == From::Settings { input type="hidden" name="back" value="settings"; } };
    let status = app.core.wallet().status();
    let pending = app.wallet_pending.lock().unwrap();
    let connecting = matches!(status, Status::Connecting);
    html! {
        div id="wallet" class="wallet" aria-live="polite"
            h-get=[connecting.then_some("/wallet/status")] h-trigger=[connecting.then_some("every 2s")]
            h-target=[connecting.then_some("#wallet")] h-swap=[connecting.then_some("outer")] h-push-url=[connecting.then_some("false")] {
            @match &status {
                Status::Ready(info) => {
                    p class="wallet-state on" {
                        @if info.alias.is_empty() { "Connected" } @else { "Connected · " (info.alias) }
                    }
                    @if let Some(b) = info.balance_msat { p class="wallet-balance" { (sats(b)) " sats" } }
                    p class="settings-hint" { "Zaps go out as NIP-57 requests, and your wallet pays the invoice." }
                    form method="post" action="/wallet/disconnect" h-target="#wallet" h-swap="outer"
                        h-confirm="Disconnect this wallet? Zaps stop until you connect one again." {
                        (back)
                        button type="submit" class="quiet" { "Disconnect" }
                    }
                }
                Status::Connecting => {
                    p class="wallet-state" { "Reaching the wallet…" }
                    p class="settings-hint" { "Approve in your wallet app if it asks." }
                    noscript { p { a href="/wallet" { "Check again" } } }
                }
                Status::Disconnected => {
                    p class="wallet-state" { "No wallet connected" }
                    form method="post" action="/wallet/connect" class="wallet-connect" h-target="#wallet" h-swap="outer" {
                        label for="nwc" { "Connection string" }
                        input id="nwc" type="password" name="uri" required autocomplete="off" spellcheck="false"
                            placeholder="nostr+walletconnect://…";
                        p class="settings-hint" { "Your wallet app shows it under Nostr Wallet Connect (NWC)." }
                        (back)
                        button type="submit" class="primary" { "Connect" }
                    }
                }
            }
            @if let Some(e) = &pending.error { p class="inline-error" role="alert" { (e) } }
            @if pending.uri.is_some() {
                div class="notice error" role="alert" {
                    p { (pending.notice) }
                    form method="post" action="/wallet/allow" h-target="#wallet" h-swap="outer" {
                        (back)
                        button type="submit" { "Allow & retry" }
                    }
                }
            }
            p class="settings-hint" { "The connection secret stays in this server's secret store. It's never shown again, and never in a backup." }
        }
    }
}

/// GET /wallet.
pub async fn page(State(app): State<Shared>) -> Response {
    let body = html! { (section(&app, From::Wallet)) };
    shell::page(&app, "Wallet", Nav::None, body)
}

/// GET /wallet/status: the section again, while it connects.
pub async fn status(State(app): State<Shared>) -> Response {
    shell::fragment(section(&app, From::Wallet))
}

/// Connect and wait for the answer, or for the page to show it later.
/// Connect, and wait a little for the answer. A slow wallet keeps the
/// section saying so and checking back, and its answer, when it comes,
/// is kept for the section to show.
async fn connect_and_wait(app: &Shared, uri: String) {
    let mut events = app.core.subscribe_wallet();
    *app.wallet_pending.lock().unwrap() = Pending::default();
    app.core.connect_wallet(uri.clone());
    let app = app.clone();
    let wait = tokio::spawn(async move {
        let refused = loop {
            match events.recv().await {
                Ok(WalletEvent::Status(Status::Ready(_))) => break None,
                Ok(WalletEvent::ConnectFailed(e)) => break Some(Refused::Failed(e)),
                Ok(WalletEvent::RelayScreened { verdicts }) => break Some(screened(&verdicts)),
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => break Some(Refused::Said("The wallet stopped answering.".into())),
            }
        };
        let mut p = app.wallet_pending.lock().unwrap();
        match refused {
            None => {}
            Some(Refused::Ask { notice, hosts }) => {
                *p = Pending {
                    uri: Some(uri),
                    hosts,
                    notice,
                    error: None,
                };
            }
            Some(Refused::Said(e)) => p.error = Some(e),
            Some(Refused::Failed(e)) => {
                p.error = Some(format!("Couldn't connect. {}", sentence(&e)))
            }
        }
    });
    let _ = tokio::time::timeout(CONNECT_WAIT, wait).await;
}

/// The core's words as a sentence: a capital first, a full stop last.
pub fn sentence(s: &str) -> String {
    let s = s.trim().trim_end_matches('.');
    let mut c = s.chars();
    match c.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), c.as_str()),
        None => String::new(),
    }
}

/// Why a connect didn't go through.
enum Refused {
    /// The wallet or the core said no, in its own words.
    Failed(String),
    /// Our own words: nothing you can allow would change it.
    Said(String),
    /// Private relays: yours to allow.
    Ask { notice: String, hosts: Vec<String> },
}

/// What to say about relays the core refused. A relay that isn't wss://
/// or can't be read is refused for good (the core marks those with a host
/// in brackets), so allowing it would change nothing: say so instead of
/// offering.
fn screened(verdicts: &[satori_core::net_guard::RelayVerdict]) -> Refused {
    if verdicts.iter().any(|v| v.host == "(not wss)") {
        return Refused::Said("The wallet's relay has to be a secure address, starting with wss://. Check the connection string, or ask your wallet app for a new one.".into());
    }
    if verdicts.iter().any(|v| v.host.starts_with('(')) {
        return Refused::Said("Satori couldn't read a relay in that connection string. Ask your wallet app for a new one.".into());
    }
    let hosts: Vec<String> = verdicts.iter().map(|v| v.host.clone()).collect();
    let notice = match hosts.as_slice() {
        [one] => format!(
            "This wallet's relay, {one}, is on a private network. Satori only connects to private addresses you allow."
        ),
        _ => format!(
            "This wallet's relays, {}, are on a private network. Satori only connects to private addresses you allow.",
            hosts.join(", ")
        ),
    };
    Refused::Ask { notice, hosts }
}

fn answer(app: &App, headers: &HeaderMap, back: &str) -> Response {
    let from = if back == "settings" {
        From::Settings
    } else {
        From::Wallet
    };
    if shell::is_helm_request(headers) {
        return shell::fragment(section(app, from));
    }
    match from {
        From::Settings => Redirect::to("/settings#s-wallet").into_response(),
        From::Wallet => Redirect::to("/wallet").into_response(),
    }
}

#[derive(Deserialize)]
pub struct ConnectForm {
    #[serde(default)]
    uri: String,
    #[serde(default)]
    back: String,
}

#[derive(Deserialize)]
pub struct BackForm {
    #[serde(default)]
    back: String,
}

/// POST /wallet/connect.
pub async fn connect(
    State(app): State<Shared>,
    headers: HeaderMap,
    Form(f): Form<ConnectForm>,
) -> Response {
    let uri = f.uri.trim().to_string();
    if !uri.starts_with("nostr+walletconnect://") {
        app.wallet_pending.lock().unwrap().error =
            Some("Paste the connection string your wallet app shows. It starts with nostr+walletconnect://".into());
        return answer(&app, &headers, &f.back);
    }
    connect_and_wait(&app, uri).await;
    answer(&app, &headers, &f.back)
}

/// POST /wallet/allow: dial the wallet's private relays directly, as
/// asked, and try again.
pub async fn allow(
    State(app): State<Shared>,
    headers: HeaderMap,
    Form(f): Form<BackForm>,
) -> Response {
    let (uri, hosts) = {
        let mut p = app.wallet_pending.lock().unwrap();
        (p.uri.take(), std::mem::take(&mut p.hosts))
    };
    if let Some(uri) = uri {
        satori_core::net_guard::allow_direct_relays(hosts.iter().map(String::as_str));
        connect_and_wait(&app, uri).await;
    }
    answer(&app, &headers, &f.back)
}

/// POST /wallet/disconnect: forget the wallet and its secret.
pub async fn disconnect(
    State(app): State<Shared>,
    headers: HeaderMap,
    Form(f): Form<BackForm>,
) -> Response {
    let mut events = app.core.subscribe_wallet();
    app.core.disconnect_wallet();
    let _ = tokio::time::timeout(Duration::from_secs(3), async {
        while let Ok(ev) = events.recv().await {
            if matches!(ev, WalletEvent::Status(Status::Disconnected)) {
                break;
            }
        }
    })
    .await;
    *app.wallet_pending.lock().unwrap() = Pending::default();
    if !shell::is_helm_request(&headers) {
        app.flash(Flash::Ok("Wallet disconnected.".into()));
    }
    answer(&app, &headers, &f.back)
}
