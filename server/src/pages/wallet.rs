//! The Wallet page, with a tab for Lightning and one for the Scruple eCash
//! wallet inside Satori (scruple.rs).
//!
//! Lightning (#17) is a Nostr Wallet Connect connection, through the core's
//! payer. Paste the connection string
//! your wallet app shows; zaps then pay through it.
//!
//! The connection secret goes to the core's secret store and never comes
//! back into a page. While a connection waits for "Allow & retry" (a
//! wallet relay on a private network), the string is held in memory only.

use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use satori_core::wallet::{Status, WalletEvent, WalletInfo};
use serde::Deserialize;

use crate::form::Form;
use crate::shell::{self, Icon, Nav, icon};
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
                    (balance_line(info, true))
                    p class="wallet-state on" {
                        @if info.alias.is_empty() { "Connected" } @else { "Connected to " (info.alias) }
                    }
                    p class="settings-hint" { "To add sats or see your payments, open your wallet app." }
                    @let dialog = crate::render::dialog_id("wallet");
                    button type="button" class="quiet danger" popovertarget=(dialog) { "Disconnect wallet" }
                    (crate::render::confirm(&dialog, "Disconnect this wallet?", "Zaps stop until you connect one again.", html! {
                        form method="post" action="/wallet/disconnect" h-target="#wallet" h-swap="outer" {
                            (back)
                            button type="submit" class="primary" { "Disconnect wallet" }
                        }
                    }))
                }
                Status::Connecting => {
                    p class="wallet-state" { "Reaching your wallet…" }
                    p class="settings-hint" { "If it asks, approve the connection there." }
                    noscript { p { a href="/wallet?tab=lightning" { "Check again" } } }
                }
                Status::Disconnected => {
                    @if from == From::Wallet {
                        div class="wallet-intro" {
                            (icon(Icon::Zap))
                            h2 { "Connect a Lightning wallet" }
                        }
                    }
                    p class="settings-hint" { "Zap in sats from a wallet that supports Nostr Wallet Connect, such as Alby, Zeus, Rizful or Minibits." }
                    form method="post" action="/wallet/connect" class="wallet-connect" h-target="#wallet" h-swap="outer" {
                        label for="nwc" { "Connection string" }
                        input id="nwc" type="password" name="uri" required autocomplete="off" spellcheck="false"
                            placeholder="nostr+walletconnect://…" aria-describedby="nwc-hint";
                        p id="nwc-hint" class="settings-hint" { "Create a connection in your wallet app, then paste it here." }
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
            @if !matches!(status, Status::Ready(_)) {
                p class="settings-hint wallet-note" {
                    "With this connection, Satori can spend from your wallet, up to any limit you set there. It stays on this server, is never shown again, and is never in a backup."
                }
            }
        }
    }
}

/// The balance, if the wallet shares one. `ask` has the page look again
/// once the wallet has answered.
fn balance_line(info: &WalletInfo, ask: bool) -> Markup {
    html! {
        p id="wallet-balance" class="wallet-balance"
            h-get=[ask.then_some("/wallet/balance")] h-trigger=[ask.then_some("load delay:1500ms")]
            h-target=[ask.then_some("#wallet-balance")] h-swap=[ask.then_some("outer")] h-push-url=[ask.then_some("false")] {
            @if let Some(b) = info.balance_msat { (crate::render::sats(b / 1000)) }
        }
    }
}

/// GET /wallet/balance: the balance again.
pub async fn balance(State(app): State<Shared>) -> Response {
    let info = match app.core.wallet().status() {
        Status::Ready(info) => info,
        _ => WalletInfo::default(),
    };
    shell::fragment(balance_line(&info, false))
}

#[derive(Deserialize)]
pub struct TabQuery {
    #[serde(default)]
    tab: String,
}

/// The Wallet page's tabs: the wallet you connect, and the one in Satori.
pub fn tabs(scruple: bool) -> Markup {
    html! {
        nav class="segments wallet-tabs" aria-label="Wallets" {
            a href="/wallet?tab=lightning" aria-current=[(!scruple).then_some("page")] { (icon(Icon::Zap)) "Lightning" }
            a href="/wallet?tab=scruple" aria-current=[scruple.then_some("page")] { (crate::payto::mark("scruple")) "Scruple" }
        }
    }
}

/// GET /wallet. Opens on the wallet you have, Lightning first.
pub async fn page(
    State(app): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<TabQuery>,
) -> Response {
    let scruple = match q.tab.as_str() {
        "scruple" => true,
        "lightning" => false,
        _ => {
            matches!(app.core.wallet().status(), Status::Disconnected)
                && app.core.scruple().with_state(|s| s.exists)
        }
    };
    if scruple {
        return crate::pages::scruple::tab(&app, &headers).await;
    }
    app.core.refresh_wallet_balance();
    shell::page(
        &app,
        "Wallet",
        Nav::None,
        html! { (tabs(false)) (section(&app, From::Wallet)) },
    )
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
                p.error = Some(format!("Couldn't connect. {}", crate::render::sentence(&e)))
            }
        }
    });
    let _ = tokio::time::timeout(CONNECT_WAIT, wait).await;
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
        From::Settings => Redirect::to("/settings?tab=wallet").into_response(),
        From::Wallet => Redirect::to("/wallet?tab=lightning").into_response(),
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
