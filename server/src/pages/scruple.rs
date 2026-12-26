//! The Scruple tab of the Wallet page (design.md, "Zaps and wallets";
//! satori-desktop D188), after desktop's `views/scruple.rs`: set up or
//! import a wallet, its balance, sending and receiving, recent payments,
//! and its settings.
//!
//! The wallet itself is the core's. It lives in the server's data folder,
//! encrypted, with its password in the core's secret file beside it, so
//! whoever can read that folder can spend from it.
//!
//! Each step is a page, so it works without JavaScript. The 24 words are
//! only ever in the answer to pressing Show words, and pages with money or
//! words on them are never stored by the browser.
//!
//! Work that takes money out, or takes long, runs on its own ([`run`]): it
//! carries on when the page goes away, and only one runs at a time.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::Response;
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::manager::scruple::ReceivingEdit;
use satori_core::scruple::wallet::Receiving;
use satori_core::scruple::{
    Direction, MintState, Problem, Record, RecordKind, RecordStatus, State as Wallet, xsl,
};
use serde::Deserialize;
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

use crate::form::Form;
use crate::pages::zap::whole_number;
use crate::render::{self, counted, grouped, sentence};
use crate::shell::{self, Nav};
use crate::signer;
use crate::state::{App, Flash, Shared};

pub const HOME: &str = "/wallet?tab=scruple";
const WORD_COUNT: usize = 24;
/// Recent payments on the first page.
const RECENT: usize = 5;
/// A QR code with more than this is too dense for a phone's camera.
const MAX_QR_LEN: usize = 1_200;
/// How long a page waits for the wallet before it shows what's happening.
const WAIT: Duration = Duration::from_secs(25);

const GET_ZAPPED: &str = "Publishes your Scruple key and mint on Nostr, so people can zap you even while you're offline.";
const EXPERIMENTAL: &str = "Scruple eCash is experimental. Keep only what you can afford to lose.";
const STARTED: &str = "That payment was already started, so it wasn't sent again. Check your recent payments before you try again.";
const OUT_OF_DATE: &str =
    "This page was out of date, so nothing was sent now. Check your recent payments first.";

/// What the wallet is busy with, and what went wrong with the last thing
/// nobody waited for.
#[derive(Default)]
pub struct Work {
    doing: Option<&'static str>,
    problem: Option<String>,
    /// Zaps being paid or delivered. They run beside the rest, but the
    /// wallet can't be deleted under them.
    zaps: usize,
    /// The mint is being asked how things stand.
    checking: bool,
    checked: Option<Instant>,
    opening: bool,
    /// People whose profile was asked for. Some have none, and the page
    /// looks again every few seconds.
    asked: HashMap<PublicKey, Instant>,
    /// When the relays last didn't say whether someone takes Scruple.
    silent: HashMap<PublicKey, Instant>,
}

/// How long the relays aren't asked again about someone.
const SILENT_FOR: Duration = Duration::from_secs(15);

/// Whether the relays were just asked how `who` takes Scruple, and gave no
/// answer. Every step of a zap page would ask them again.
pub fn no_answer_lately(app: &App, who: &PublicKey) -> bool {
    let work = app.scruple_work.lock().unwrap();
    work.silent
        .get(who)
        .is_some_and(|at| at.elapsed() < SILENT_FOR)
}

pub fn note_no_answer(app: &App, who: PublicKey) {
    let mut work = app.scruple_work.lock().unwrap();
    work.silent.retain(|_, at| at.elapsed() < SILENT_FOR);
    work.silent.insert(who, Instant::now());
}

const DELETING: &str = "Deleting your wallet…";
/// The mint isn't asked more often than this, however many pages are open.
const CHECK_GAP: Duration = Duration::from_secs(5);
/// How long the small things may wait for the wallet.
const SHORT_WAIT: Duration = Duration::from_secs(20);

/// A zap that's under way.
pub struct Zapping(Shared);

impl Zapping {
    /// None while the wallet is being deleted.
    pub fn start(app: &Shared) -> Option<Zapping> {
        let mut work = app.scruple_work.lock().unwrap();
        if work.doing == Some(DELETING) {
            return None;
        }
        work.zaps += 1;
        Some(Zapping(app.clone()))
    }

    /// Under way until `zap` ends, whether or not anyone waits for it.
    pub fn until(self, zap: JoinHandle<Result<(), Problem>>) -> JoinHandle<Result<(), Problem>> {
        tokio::spawn(async move {
            let done = zap.await.unwrap_or(Err(Problem::Unfinished));
            drop(self);
            done
        })
    }
}

impl Drop for Zapping {
    fn drop(&mut self) {
        self.0.scruple_work.lock().unwrap().zaps -= 1;
    }
}

// --- words for things ----------------------------------------------------------

/// "1 grain" or "10,000 grains".
pub fn grains(n: u64) -> String {
    format!("{} {}", grouped(n), if n == 1 { "grain" } else { "grains" })
}

/// What an amount of grains is in: "grains · 0.0001 XSL".
pub fn unit(n: u64) -> String {
    format!("grains · {} XSL", xsl(n))
}

/// The core's words, for a wallet that's on the server.
pub fn problem(p: Problem) -> &'static str {
    match p {
        Problem::Storage => "Couldn't open or save the wallet on this server.",
        Problem::Unreachable => {
            "This server couldn't reach the mint. Check its connection and try again."
        }
        p => p.message(),
    }
}

/// The wallet in a few words, for Settings.
pub fn summary(state: &Wallet) -> String {
    if !state.exists {
        "Not set up".into()
    } else if let Some(p) = state.problem {
        problem(p).into()
    } else if state.is_open() {
        grains(state.balance)
    } else {
        "Opening your wallet…".into()
    }
}

/// Zaps to you that couldn't be claimed never became money, so there's
/// nothing to show.
fn shown(records: &[Record]) -> impl Iterator<Item = &Record> {
    records.iter().filter(|r| r.amount > 0)
}

fn signed_amount(r: &Record) -> String {
    let sign = match r.kind.direction() {
        Direction::In => '+',
        Direction::Out => '-',
    };
    format!("{sign}{}", grouped(r.amount))
}

/// None once there's nothing left to say.
fn status(r: &Record) -> Option<&'static str> {
    match r.status {
        RecordStatus::Done => None,
        RecordStatus::Failed if r.kind == RecordKind::Deposit => Some("Failed"),
        RecordStatus::Failed => Some("Didn't go through"),
        RecordStatus::Pending if r.is_undelivered() => Some("Not delivered yet"),
        RecordStatus::Pending if r.kind == RecordKind::Deposit => {
            Some("Waiting for the XSL to arrive")
        }
        RecordStatus::Pending if r.kind == RecordKind::TokenSent && r.token.is_some() => {
            Some("Not shared yet")
        }
        RecordStatus::Pending => Some("Pending"),
    }
}

/// The eCash or address a payment's page offers to copy.
fn copyable(r: &Record) -> Option<&str> {
    match r.kind {
        RecordKind::TokenSent => r.token.as_deref(),
        // Paying an old deposit address could lose the money.
        RecordKind::Deposit if r.is_pending() => r.address.as_deref(),
        RecordKind::Withdrawal => r.address.as_deref(),
        _ => None,
    }
}

fn person(r: &Record) -> Option<PublicKey> {
    PublicKey::from_hex(r.person.as_deref()?).ok()
}

fn title(app: &App, r: &Record) -> String {
    let name = || match person(r) {
        Some(pk) => match app.core.profile_of(&pk) {
            Some(p) => render::name(&pk, &HashMap::from([(pk, p)])),
            None => render::short_key(&pk),
        },
        None => "someone".into(),
    };
    match r.kind {
        RecordKind::ZapSent => format!("Zap to {}", name()),
        RecordKind::ZapReceived => format!("Zap from {}", name()),
        RecordKind::TokenSent => "Sent as eCash".into(),
        RecordKind::TokenReceived => "Received as eCash".into(),
        RecordKind::Deposit if r.status == RecordStatus::Done => "Added from on-chain".into(),
        RecordKind::Deposit => "On-chain deposit".into(),
        RecordKind::Withdrawal => "Sent on-chain".into(),
    }
}

fn delete_warning(state: &Wallet) -> String {
    let holds = holds(state);
    match state.receiving {
        // Deleting this one changes nothing about those.
        Receiving::Off | Receiving::AnotherWallet => holds,
        Receiving::On | Receiving::Unknown => {
            format!("{holds} People can no longer zap you in Scruple.")
        }
    }
}

/// What deleting the wallet would lose.
fn holds(state: &Wallet) -> String {
    let mut text = if state.is_open() {
        format!(
            "It holds {}. Without your 24 words, they're gone for good.",
            grains(state.balance + state.leaving + state.unfinished)
        )
    } else {
        "This wallet isn't open, so Satori can't say how much it holds. Without your 24 words, it's gone for good.".into()
    };
    // The words bring back money in the wallet, not money that's on its way.
    let open = state.open_payments();
    if open > 0 {
        let it = if open == 1 { "it" } else { "them" };
        text.push_str(&format!(
            " {} finished. Your words may not bring {it} back.",
            counted(open, "payment isn't", "payments aren't")
        ));
    }
    text
}

/// Whether what's on this page can be read on its way to the browser: plain
/// http to anything but this computer, an onion address or Tailscale.
fn is_exposed(headers: &HeaderMap) -> bool {
    let get = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    if crate::auth::behind_https() || get("x-forwarded-proto") == Some("https") {
        return false;
    }
    let host = get("host").unwrap_or_default();
    let name = if host.starts_with('[') {
        host.split(']')
            .next()
            .unwrap_or(host)
            .trim_start_matches('[')
    } else {
        host.split(':').next().unwrap_or(host)
    };
    // Tailscale encrypts what goes over it, names and addresses alike.
    let encrypted = |ip: std::net::IpAddr| match ip {
        std::net::IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            v4.is_loopback() || (a == 100 && (64..128).contains(&b))
        }
        std::net::IpAddr::V6(v6) => {
            v6.is_loopback() || v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0]
        }
    };
    !(name == "localhost"
        || name.ends_with(".localhost")
        || name.ends_with(".onion")
        || name.ends_with(".ts.net")
        || name.parse().is_ok_and(encrypted))
}

fn exposed_warning(headers: &HeaderMap) -> Markup {
    html! {
        @if is_exposed(headers) {
            p class="notice error" role="alert" {
                "This page isn't encrypted on its way to your browser, so someone on the network could take over your session and spend from this wallet. Open Satori over HTTPS, Tor or Tailscale before you use it."
            }
        }
    }
}

// --- running things ------------------------------------------------------------

/// What came of [`run`].
enum Ran<T> {
    Done(T),
    Failed(String),
    /// Still going when the page stopped waiting.
    Slow,
    /// Something else is still going.
    Busy,
}

/// Works with the wallet, one thing at a time. It carries on when nobody
/// waits any more, and then what went wrong is kept for the next page.
async fn run<T: Send + 'static>(
    app: &Shared,
    doing: &'static str,
    work: impl Future<Output = Result<T, &'static str>> + Send + 'static,
) -> Ran<T> {
    {
        let mut slot = app.scruple_work.lock().unwrap();
        if slot.doing.is_some() || (doing == DELETING && slot.zaps > 0) {
            return Ran::Busy;
        }
        slot.doing = Some(doing);
        slot.problem = None;
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    let shared = app.clone();
    let account = app.core.scruple().with_state(|s| s.account.clone());
    tokio::spawn(async move {
        // In a task of its own, so a panic can't leave the slot taken.
        let done = tokio::spawn(work)
            .await
            .unwrap_or(Err(problem(Problem::Unfinished)))
            .map_err(str::to_string);
        let mut slot = shared.scruple_work.lock().unwrap();
        slot.doing = None;
        if let Err(Err(why)) = tx.send(done) {
            // An answer for the account before this one says nothing.
            if shared.core.scruple().with_state(|s| s.account == account) {
                slot.problem = Some(why);
            }
        }
    });
    match tokio::time::timeout(WAIT, rx).await {
        Ok(Ok(Ok(v))) => Ran::Done(v),
        Ok(Ok(Err(why))) => Ran::Failed(why),
        Ok(Err(_)) => Ran::Failed(problem(Problem::Unfinished).into()),
        Err(_) => Ran::Slow,
    }
}

pub const BUSY: &str = "Your wallet is still working on the last thing. Try again in a moment.";

/// Asks the mint how things stand, without waiting for it.
pub fn check(app: &Shared) {
    {
        let mut work = app.scruple_work.lock().unwrap();
        let just_now = work.checked.is_some_and(|at| at.elapsed() < CHECK_GAP);
        if work.doing.is_some() || work.checking || just_now {
            return;
        }
        work.checking = true;
    }
    let app = app.clone();
    tokio::spawn(async move {
        let core = app.core.clone();
        // In a task of its own, so a panic can't leave it marked as going.
        let _ = tokio::spawn(async move { core.scruple().refresh().await }).await;
        let mut work = app.scruple_work.lock().unwrap();
        work.checking = false;
        work.checked = Some(Instant::now());
    });
}

/// Opens the wallet if there is one and it isn't open, and gives it a
/// moment. What goes wrong shows up in its state.
pub async fn opened(app: &Shared) -> Wallet {
    let mut changes = app.core.scruple().subscribe();
    let state = app.core.scruple().state();
    if !state.exists || state.is_open() {
        return state;
    }
    let first = !std::mem::replace(&mut app.scruple_work.lock().unwrap().opening, true);
    if first {
        let app = app.clone();
        tokio::spawn(async move {
            let core = app.core.clone();
            let _ = tokio::spawn(async move { core.scruple().open().await }).await;
            app.scruple_work.lock().unwrap().opening = false;
        });
    }
    // Not longer: a page that's still opening says so, and looks again.
    let _ = tokio::time::timeout(Duration::from_millis(1500), async {
        // What went wrong the last time isn't the answer to this try.
        if state.problem.is_some() && changes.changed().await.is_err() {
            return;
        }
        let _ = changes
            .wait_for(|s| s.is_open() || s.problem.is_some() || !s.exists)
            .await;
    })
    .await;
    app.core.scruple().state()
}

// --- pages ---------------------------------------------------------------------

/// Nothing here may stay behind in the browser: addresses, eCash, words.
fn private(mut res: Response) -> Response {
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// A page of the wallet, below its first one.
fn show(app: &App, title: &str, url: &str, back: &str, body: Markup) -> Response {
    let body = html! { div id="scruple" class="wallet scruple" { (body) } };
    private(shell::whole_page(
        shell::page_with_back(app, title, Nav::None, None, back, body),
        url,
    ))
}

fn go(headers: &HeaderMap, url: &str) -> Response {
    private(shell::go(headers, url))
}

fn error_line(error: Option<&str>) -> Markup {
    html! { @if let Some(e) = error { p class="inline-error" role="alert" { (e) } } }
}

fn balance(n: u64) -> Markup {
    html! {
        p class="scruple-balance" {
            strong { (grouped(n)) }
            span { (unit(n)) }
        }
    }
}

fn mark() -> Markup {
    crate::payto::mark("scruple")
}

/// The small things, which nobody should have to wait for forever.
async fn soon<T>(work: impl Future<Output = Result<T, Problem>>) -> Result<T, &'static str> {
    match tokio::time::timeout(SHORT_WAIT, work).await {
        Ok(done) => done.map_err(problem),
        Err(_) => Err(BUSY),
    }
}

/// The tab: the wallet, or setting one up.
pub async fn tab(app: &Shared, headers: &HeaderMap) -> Response {
    let state = opened(app).await;
    if state.exists {
        check(app);
        want_profiles(app, &state);
    }
    // Its own look for news gets just this piece, so it can't take a
    // message that was meant for a page.
    if shell::is_fragment_request(headers) {
        let kept = app.scruple_work.lock().unwrap().problem.clone();
        return private(shell::fragment(home(
            app,
            headers,
            &state,
            kept.as_deref(),
            "",
        )));
    }
    let kept = app.scruple_work.lock().unwrap().problem.take();
    let body = html! {
        (crate::pages::wallet::tabs(true))
        (home(app, headers, &state, kept.as_deref(), ""))
    };
    private(shell::page(app, "Wallet", Nav::None, body))
}

/// How long a missing profile isn't asked for again.
const ASK_AGAIN: Duration = Duration::from_secs(300);

fn want_profiles(app: &Shared, state: &Wallet) {
    let unknown: Vec<PublicKey> = state
        .records
        .iter()
        .filter_map(person)
        .filter(|pk| app.core.profile_of(pk).is_none())
        .take(50)
        .collect();
    let unknown: Vec<PublicKey> = {
        let asked = &mut app.scruple_work.lock().unwrap().asked;
        asked.retain(|_, at| at.elapsed() < ASK_AGAIN);
        unknown
            .into_iter()
            .filter(|pk| asked.insert(*pk, Instant::now()).is_none())
            .collect()
    };
    if !unknown.is_empty() {
        let mut rx = app.core.ensure_profiles(unknown);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
    }
}

/// Makes the page look again by itself: morphs `#id` from `url`. It sits
/// inside what it replaces and has a name of its own, so it stops, or
/// changes its pace, once the new piece says so.
fn look_again(url: &str, id: &str, seconds: Option<u32>) -> Markup {
    html! {
        @if let Some(s) = seconds {
            div id={ (id) "-again-" (s) } hidden h-get=(url) h-trigger={ "every " (s) "s visible" } h-sync="drop"
                h-select={ "#" (id) } h-target={ "#" (id) } h-swap="morph" h-push-url="false" {}
        }
    }
}

/// `mint`: another mint's address, typed into the import form.
fn home(app: &App, headers: &HeaderMap, state: &Wallet, error: Option<&str>, mint: &str) -> Markup {
    let doing = app.scruple_work.lock().unwrap().doing;
    let waiting = state.records.iter().any(Record::is_waiting_for_mint);
    let opening = state.exists && !state.is_open() && state.problem.is_none();
    // Looks again by itself while something is under way. Not while
    // there's a form to fill in.
    let again = if doing.is_some() || opening {
        Some(2)
    } else if state.exists && waiting {
        Some(10)
    } else {
        None
    };
    html! {
        div id="scruple" class="wallet scruple" {
            (look_again(HOME, "scruple", again))
            (exposed_warning(headers))
            @if let Some(doing) = doing {
                p class="settings-hint" role="status" { (doing) " You can leave this page, it carries on." }
                noscript { p { a href=(HOME) { "Check again" } } }
            }
            @if !state.exists {
                @if doing.is_none() { (setup(error, mint)) }
            } @else {
                (error_line(error))
                (wallet(app, state))
            }
        }
    }
}

fn wallet(app: &App, state: &Wallet) -> Markup {
    let moving = state.leaving + state.unfinished;
    let recent: Vec<&Record> = shown(&state.records).take(RECENT + 1).collect();
    html! {
        @if !state.words_saved && state.is_open() {
            div class="notice error" {
                p { "You haven't saved your 24 words yet." }
                p { a class="button" href="/wallet/scruple/words" { "Save them" } }
            }
        }
        @if let Some(p) = state.waiting_for {
            p class="notice" {
                (counted(state.waiting, "zap is", "zaps are")) " waiting to be collected. " (problem(p))
            }
        }
        @if !state.is_open() {
            @match state.problem {
                Some(p) => {
                    p class="inline-error" role="alert" { (problem(p)) }
                    a class="button primary" href=(HOME) { "Try again" }
                    (delete_row(state))
                }
                None => {
                    p class="settings-hint" role="status" { "Opening your wallet…" }
                    noscript { p { a href=(HOME) { "Check again" } } }
                }
            }
        } @else {
            (balance(state.balance))
            @if moving > 0 {
                p class="settings-hint centered" {
                    (grains(moving)) " set aside for a payment that isn't finished. What isn't used comes back."
                }
            }
            div class="scruple-buttons" {
                a class="button" href="/wallet/scruple/send" { "Send" }
                a class="button" href="/wallet/scruple/receive" { "Receive" }
                a class="button" href="/wallet/scruple/settings" { "Settings" }
            }
            @if !recent.is_empty() {
                div class="scruple-recent" {
                    h2 { "Recent payments" }
                    @if recent.len() > RECENT { a href="/wallet/scruple/payments" { "View all" } }
                }
                (record_list(app, recent.into_iter().take(RECENT)))
            }
        }
    }
}

fn setup(error: Option<&str>, mint: &str) -> Markup {
    html! {
        div class="wallet-intro" {
            (mark())
            h2 { "Scruple eCash" }
        }
        p class="settings-hint" { "A small wallet inside Satori, for zaps in Scruple (XSL)." }
        (error_line(error))
        div class="scruple-panel" {
            h3 { "New to Scruple?" }
            p class="settings-hint" { "Satori makes a wallet on this server and shows you 24 words to write down." }
            form method="post" action="/wallet/scruple/create" {
                button type="submit" class="primary" { "Create wallet" }
            }
        }
        div class="scruple-panel" {
            h3 { "Import a wallet" }
            form method="post" action="/wallet/scruple/import" autocomplete="off" {
                label for="scruple-phrase" { "Its 24 words, with spaces between them" }
                // Hidden by the stylesheet. In a password field, a browser
                // would offer to save the words.
                textarea id="scruple-phrase" class="masked" name="phrase" rows="3" required autocomplete="off"
                    autocapitalize="none" spellcheck="false" aria-describedby="scruple-phrase-hint" {}
                p id="scruple-phrase-hint" class="settings-hint" {
                    "The words stay on this server, encrypted. Satori never sends them anywhere else."
                }
                p class="notice" {
                    "Use these words in one app at a time. With two apps spending from them, a payment can fail or money can get lost."
                }
                p class="settings-hint" {
                    "Finds the Scruple eCash these words hold, including from Scroop and the Scruple app. On-chain XSL stays where it is."
                }
                details open[!mint.is_empty()] {
                    summary { "Used another mint? Add its address" }
                    label for="scruple-mint" class="visually-hidden" { "Mint address" }
                    input id="scruple-mint" type="text" name="mint" value=(mint) autocomplete="off"
                        spellcheck="false" placeholder="https://…";
                }
                button type="submit" class="primary" { "Import wallet" }
            }
        }
        p class="settings-hint" {
            "Your balance is held by a mint, scruple.grownostr.org. It's run by 5 operators, and 4 have to agree on every payment."
        }
        p class="notice" { (EXPERIMENTAL) }
        p class="settings-hint" {
            "The wallet is kept in Satori's data folder. Anyone who gets into this server could spend from it."
        }
    }
}

/// The tab again, with what went wrong.
fn home_again(app: &App, headers: &HeaderMap, error: &str, mint: &str) -> Response {
    let state = app.core.scruple().state();
    let body = html! {
        (crate::pages::wallet::tabs(true))
        (home(app, headers, &state, Some(error), mint))
    };
    private(shell::whole_page(
        shell::page(app, "Wallet", Nav::None, body),
        HOME,
    ))
}

/// POST /wallet/scruple/create.
pub async fn create(State(app): State<Shared>, headers: HeaderMap) -> Response {
    if app.core.scruple().with_state(|s| s.exists) {
        return go(&headers, HOME);
    }
    let core = app.core.clone();
    let made = run(&app, "Creating your wallet…", async move {
        core.scruple().create().await.map_err(problem)
    })
    .await;
    match made {
        Ran::Done(()) => go(&headers, "/wallet/scruple/words"),
        Ran::Failed(why) => home_again(&app, &headers, &why, ""),
        Ran::Slow | Ran::Busy => go(&headers, HOME),
    }
}

#[derive(Deserialize)]
pub struct ImportForm {
    phrase: Zeroizing<String>,
    #[serde(default)]
    mint: String,
}

/// POST /wallet/scruple/import.
pub async fn import(
    State(app): State<Shared>,
    headers: HeaderMap,
    Form(f): Form<ImportForm>,
) -> Response {
    let mint = f.mint.trim().to_string();
    let count = word_count(&f.phrase);
    if count != WORD_COUNT {
        let why = format!(
            "That's {}. A wallet has {WORD_COUNT}.",
            counted(count, "word", "words")
        );
        return home_again(&app, &headers, &why, &mint);
    }
    let core = app.core.clone();
    let mints = Vec::from_iter((!mint.is_empty()).then(|| mint.clone()));
    let found = run(&app, "Looking for your eCash…", async move {
        core.scruple()
            .restore(f.phrase, mints)
            .await
            .map_err(problem)
    })
    .await;
    match found {
        Ran::Done(_) => go(&headers, "/wallet/scruple/ready?back=1"),
        Ran::Failed(why) => home_again(&app, &headers, &why, &mint),
        Ran::Slow | Ran::Busy => go(&headers, HOME),
    }
}

/// How many words are in the field, counted as the wallet reads them but
/// without copying any.
fn word_count(text: &str) -> usize {
    text.split(|c: char| !c.is_ascii_alphabetic())
        .filter(|w| !w.is_empty())
        .count()
}

// --- the 24 words ----------------------------------------------------------------

fn words_page(
    app: &App,
    headers: &HeaderMap,
    words: Option<&Zeroizing<String>>,
    error: Option<&str>,
) -> Response {
    let saved = app.core.scruple().with_state(|s| s.words_saved);
    let title = if saved {
        "Your 24 words"
    } else {
        "Write down these 24 words"
    };
    let listed: Vec<&str> = words.map_or(vec!["•••••"; WORD_COUNT], |w| {
        w.split_whitespace().collect()
    });
    let body = html! {
        p class="settings-hint" {
            "They're the only way to get your balance back if you lose this server. Anyone who has them can spend it."
        }
        (exposed_warning(headers))
        ol class="scruple-words" aria-hidden=[words.is_none().then_some("true")] {
            @for w in &listed { li { (w) } }
        }
        @if words.is_some() {
            p { a class="button" href="/wallet/scruple/words" { "Hide words" } }
        } @else {
            form method="post" action="/wallet/scruple/words" {
                button type="submit" class=[(!saved).then_some("primary")] { "Show words" }
            }
        }
        p class="settings-hint" {
            "Paper is safest. Make sure nobody can see your screen, and don't take a screenshot."
        }
        (error_line(error))
        @if !saved {
            // Nobody writes down what they haven't seen.
            @if words.is_some() {
                form method="post" action="/wallet/scruple/words/saved" {
                    button type="submit" class="primary" { "I've written them down" }
                }
            }
            p class="centered" { a class="quiet" href="/wallet/scruple/ready" { "Remind me later" } }
        }
    };
    show(
        app,
        title,
        "/wallet/scruple/words",
        "/wallet/scruple/settings",
        body,
    )
}

/// GET /wallet/scruple/words: the words, covered. They aren't in the page.
pub async fn words(State(app): State<Shared>, headers: HeaderMap) -> Response {
    if !opened(&app).await.is_open() {
        return go(&headers, HOME);
    }
    words_page(&app, &headers, None, None)
}

/// POST /wallet/scruple/words: the words. A POST, so no address shows them.
pub async fn reveal(State(app): State<Shared>, headers: HeaderMap) -> Response {
    match soon(app.core.scruple().words()).await {
        Ok(w) => words_page(&app, &headers, Some(&w), None),
        Err(why) => words_page(&app, &headers, None, Some(why)),
    }
}

/// POST /wallet/scruple/words/saved.
pub async fn words_saved(State(app): State<Shared>, headers: HeaderMap) -> Response {
    match soon(app.core.scruple().mark_words_saved()).await {
        Ok(()) => go(&headers, "/wallet/scruple/ready"),
        Err(why) => words_page(&app, &headers, None, Some(why)),
    }
}

// --- the wallet is ready ---------------------------------------------------------

#[derive(Deserialize, Default)]
pub struct ReadyQuery {
    /// It was imported.
    #[serde(default)]
    back: Option<String>,
}

/// GET /wallet/scruple/ready: the end of the setup.
pub async fn ready(
    State(app): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<ReadyQuery>,
) -> Response {
    let state = opened(&app).await;
    // Zaps are on already, so there's nothing left to choose.
    if !state.is_open() || (q.back.is_none() && state.receiving == Receiving::On) {
        return go(&headers, HOME);
    }
    let mints: Vec<&str> = state
        .mints
        .iter()
        .filter(|m| m.balance > 0)
        .map(MintState::host)
        .collect();
    let title = if q.back.is_some() {
        "Your wallet is back"
    } else {
        "Your wallet is ready"
    };
    let body = html! {
        div class="wallet-intro" { (mark()) }
        @if q.back.is_some() {
            (balance(state.balance))
            p class="settings-hint centered" {
                @if mints.is_empty() { "No eCash was found for these words. If it was at another mint, delete this wallet from its Settings, then import the words again with that mint's address." }
                @else { "Found on " (mints.join(", ")) }
            }
        } @else {
            p class="settings-hint centered" { "Add some XSL to start zapping, or wait for someone to zap you." }
        }
        @if state.receiving != Receiving::On {
            div class="scruple-panel" {
                h3 { "Get zapped in Scruple" }
                p class="settings-hint" { (GET_ZAPPED) }
                p class="settings-hint" {
                    "If another app, such as Scroop, set up a different Scruple key for you, Satori asks before replacing it."
                }
                form method="post" action="/wallet/scruple/receiving" {
                    input type="hidden" name="on" value="1";
                    button type="submit" class="primary" { "Turn on" }
                }
            }
            p class="centered" { a class="quiet" href=(HOME) { "Do this later" } }
        } @else {
            a class="button primary" href=(HOME) { "Done" }
        }
    };
    show(&app, title, "/wallet/scruple/ready", HOME, body)
}

// --- settings --------------------------------------------------------------------

/// What the settings page asks before going on.
#[derive(Clone, Copy, PartialEq)]
enum Ask {
    Replace,
    /// Zaps couldn't be turned off first.
    DeleteAnyway,
}

fn question(title: &str, text: &str, buttons: Markup) -> Markup {
    html! {
        div class="zap-sure" role="group" aria-labelledby="scruple-ask" {
            p id="scruple-ask" role="alert" { strong { (title) } " " (text) }
            div class="zap-buttons" { (buttons) }
        }
    }
}

fn settings_page(app: &App, error: Option<&str>, ask: Option<Ask>, mint: &str) -> Response {
    let state = app.core.scruple().state();
    let on = state.receiving == Receiving::On;
    let cancel =
        |label: &str| html! { a class="button" href="/wallet/scruple/settings" { (label) } };
    let body = html! {
        form class="zap-instant" method="post" action="/wallet/scruple/receiving" {
            input type="hidden" name="on" value=(if on { "0" } else { "1" });
            button type="submit" class="switch" role="switch" aria-checked=(if on { "true" } else { "false" })
                disabled[!state.can_zap() || ask.is_some()] {
                span { "Get zapped in Scruple" }
            }
            p class="settings-hint" { (GET_ZAPPED) }
        }
        @if ask == Some(Ask::Replace) {
            (question(
                "Replace your other Scruple wallet?",
                "Another app set up a different wallet for your zaps. If you replace it, new zaps come here. Zaps already sent to the other wallet stay there.",
                html! {
                    (cancel("Keep the other one"))
                    form method="post" action="/wallet/scruple/receiving" {
                        input type="hidden" name="on" value="1";
                        button type="submit" class="primary" name="replace" value="1" { "Replace" }
                    }
                },
            ))
        } @else if state.receiving == Receiving::AnotherWallet {
            p class="settings-hint" {
                "Your zaps go to a wallet another app set up. Turn this on to get them here instead."
            }
        }
        (error_line(error))
        p { a class="button" href="/wallet/scruple/words" { "Show my 24 words" } }
        h2 { "Mints" }
        ul class="scruple-mints" {
            @for m in &state.mints {
                li {
                    span { (m.host()) }
                    span class="settings-hint" {
                        (grains(m.balance)) " · " (m.threshold) " of " (m.operators) " operators must agree"
                    }
                }
            }
        }
        details open[!mint.is_empty()] {
            summary { "Add a mint" }
            p class="settings-hint" {
                "A mint holds the money you keep there, and could lose or keep it. Only add one you trust."
            }
            form class="scruple-add" method="post" action="/wallet/scruple/mint" {
                label for="scruple-new-mint" class="visually-hidden" { "Mint address" }
                input id="scruple-new-mint" type="text" name="mint" value=(mint) required autocomplete="off"
                    spellcheck="false" placeholder="https://…";
                button type="submit" { "Add" }
            }
        }
        p class="notice" { (EXPERIMENTAL) }
        @if ask == Some(Ask::DeleteAnyway) {
            (question(
                "Delete this wallet?",
                &format!(
                    "Couldn't turn off zaps in Scruple. If you delete the wallet now, people can still zap it, and you'd need your 24 words to get that money. {}",
                    holds(&state)
                ),
                html! {
                    (cancel("Cancel"))
                    form method="post" action="/wallet/scruple/delete" {
                        (seen_fields(&state))
                        button type="submit" class="primary" name="anyway" value="1" { "Delete anyway" }
                    }
                },
            ))
        } @else {
            (delete_row(&state))
        }
    };
    show(
        app,
        "Scruple settings",
        "/wallet/scruple/settings",
        HOME,
        body,
    )
}

/// The wallet the question was about, so another one, or one with more in
/// it by now, isn't deleted on that answer.
fn seen(state: &Wallet) -> String {
    format!(
        "{}/{}/{}",
        state.key.as_deref().unwrap_or_default(),
        state.balance + state.leaving + state.unfinished,
        state.open_payments()
    )
}

fn seen_fields(state: &Wallet) -> Markup {
    html! {
        input type="hidden" name="account" value=(state.account.as_deref().unwrap_or_default());
        input type="hidden" name="seen" value=(seen(state));
    }
}

fn delete_row(state: &Wallet) -> Markup {
    let dialog = render::dialog_id("scruple");
    html! {
        button type="button" class="quiet danger" popovertarget=(dialog) { "Delete wallet from this server" }
        (render::confirm(&dialog, "Delete this wallet?", &delete_warning(state), html! {
            form method="post" action="/wallet/scruple/delete" {
                (seen_fields(state))
                button type="submit" class="primary" { "Delete wallet" }
            }
        }))
    }
}

/// GET /wallet/scruple/settings.
pub async fn settings(State(app): State<Shared>, headers: HeaderMap) -> Response {
    if !opened(&app).await.is_open() {
        return go(&headers, HOME);
    }
    settings_page(&app, None, None, "")
}

#[derive(Deserialize)]
pub struct ReceivingForm {
    #[serde(default)]
    on: String,
    #[serde(default)]
    replace: String,
}

/// POST /wallet/scruple/receiving: turn zaps on or off, which you sign.
pub async fn receiving(
    State(app): State<Shared>,
    headers: HeaderMap,
    Form(f): Form<ReceivingForm>,
) -> Response {
    let on = f.on == "1";
    let asked = app.core.set_scruple_receiving(on, f.replace == "1");
    let shared = app.clone();
    let late = headers.clone();
    let work = async move {
        match asked
            .await
            .unwrap_or_else(|_| Err(problem(Problem::Other).into()))
        {
            Ok(ReceivingEdit::Saved) => {
                shared.flash(Flash::Ok(if on {
                    "People can zap you in Scruple now.".into()
                } else {
                    "People can no longer zap you in Scruple.".into()
                }));
                go(&headers, HOME)
            }
            Ok(ReceivingEdit::AnotherWallet) => {
                settings_page(&shared, None, Some(Ask::Replace), "")
            }
            Err(why) => settings_page(&shared, Some(&sentence(&why)), None, ""),
        }
    };
    signer::work(
        &app,
        work,
        Box::new(move |app| {
            app.flash(Flash::Error(
                "Your signer or relays are taking a while. Look here again in a moment.".into(),
            ));
            go(&late, "/wallet/scruple/settings")
        }),
    )
    .await
}

#[derive(Deserialize)]
pub struct MintForm {
    #[serde(default)]
    mint: String,
}

/// POST /wallet/scruple/mint: join a mint.
pub async fn add_mint(
    State(app): State<Shared>,
    headers: HeaderMap,
    Form(f): Form<MintForm>,
) -> Response {
    let url = f.mint.trim().to_string();
    let core = app.core.clone();
    let address = url.clone();
    let joined = run(&app, "Adding the mint…", async move {
        core.scruple().join_mint(&address).await.map_err(problem)
    })
    .await;
    match joined {
        Ran::Done(()) => {
            app.flash(Flash::Ok("Mint added.".into()));
            go(&headers, "/wallet/scruple/settings")
        }
        Ran::Failed(why) => settings_page(&app, Some(&why), None, &url),
        Ran::Slow => go(&headers, HOME),
        Ran::Busy => settings_page(&app, Some(BUSY), None, &url),
    }
}

#[derive(Deserialize)]
pub struct DeleteForm {
    /// Whose wallet the page was about.
    #[serde(default)]
    account: String,
    /// What it held then: [`seen`].
    #[serde(default)]
    seen: String,
    #[serde(default)]
    anyway: String,
}

/// POST /wallet/scruple/delete. Turns zaps off first, or people would pay a
/// wallet that's gone.
pub async fn delete(
    State(app): State<Shared>,
    headers: HeaderMap,
    Form(f): Form<DeleteForm>,
) -> Response {
    let anyway = f.anyway == "1";
    let state = app.core.scruple().state();
    if state.account.as_deref() != Some(&*f.account) || !state.exists {
        return go(&headers, HOME);
    }
    if seen(&state) != f.seen {
        return home_again(&app, &headers, CHANGED, "");
    }
    {
        let work = app.scruple_work.lock().unwrap();
        if work.doing.is_some() || work.zaps > 0 {
            drop(work);
            return home_again(&app, &headers, BUSY, "");
        }
    }
    let started = Arc::new(AtomicBool::new(false));
    let (shared, late, going) = (app.clone(), headers.clone(), started.clone());
    let work = async move {
        // Another wallet's zaps aren't this one's to turn off.
        let ours = !matches!(state.receiving, Receiving::Off | Receiving::AnotherWallet);
        if !anyway && ours {
            let off = shared.core.set_scruple_receiving(false, false).await;
            if !matches!(off, Ok(Ok(_))) {
                return settings_page(&shared, None, Some(Ask::DeleteAnyway), "");
            }
        }
        // From here it isn't called off, even if nobody waits for it.
        going.store(true, Ordering::SeqCst);
        let core = shared.core.clone();
        let deleted = run(&shared, DELETING, async move {
            // Nothing else can start now, so what it holds is final.
            if core.scruple().with_state(seen) != f.seen {
                return Err(CHANGED);
            }
            core.scruple().delete(&f.account).await.map_err(problem)
        })
        .await;
        let kept = |why: &str| {
            let off = shared
                .core
                .scruple()
                .with_state(|s| ours && s.receiving == Receiving::Off);
            let also = if off { ZAPS_OFF } else { "" };
            home_again(&shared, &headers, &format!("{why}{also}"), "")
        };
        match deleted {
            Ran::Done(()) => {
                shared.flash(Flash::Ok("Wallet deleted from this server.".into()));
                go(&headers, HOME)
            }
            Ran::Failed(why) => kept(&why),
            Ran::Busy => kept(BUSY),
            Ran::Slow => go(&headers, HOME),
        }
    };
    signer::work(
        &app,
        work,
        Box::new(move |app| {
            // The page says what it's busy with.
            if !started.load(Ordering::SeqCst) {
                app.flash(Flash::Error(NOT_DELETED.into()));
            }
            go(&late, HOME)
        }),
    )
    .await
}

const ZAPS_OFF: &str = " Zaps in Scruple are off now. You can turn them on again in Settings.";
const CHANGED: &str =
    "Your wallet changed since you were asked, so it wasn't deleted. Check what it holds first.";
const NOT_DELETED: &str = "Your signer or the relays took too long, so the wallet wasn't deleted. Zaps in Scruple may still be turned off if you approve it later.";

// --- sending and receiving -------------------------------------------------------

#[derive(Deserialize, Default)]
pub struct MoveForm {
    /// "ecash", or on-chain.
    #[serde(default)]
    way: String,
    #[serde(default)]
    amount: String,
    #[serde(default)]
    address: String,
    #[serde(default)]
    mint: String,
    #[serde(default)]
    token: Zeroizing<String>,
    #[serde(default)]
    once: String,
}

impl MoveForm {
    fn as_ecash(&self) -> bool {
        self.way == "ecash"
    }
}

fn way_tabs(url: &str, ecash: bool) -> Markup {
    html! {
        nav class="segments" aria-label="How" {
            a href=(url) aria-current=[(!ecash).then_some("true")] { "On-chain" }
            a href={ (url) "?way=ecash" } aria-current=[ecash.then_some("true")] { "eCash" }
        }
    }
}

/// The mint picked, or the one with the most in it.
fn pick<'a>(state: &'a Wallet, id: &str) -> Option<&'a MintState> {
    let mints = &state.mints;
    mints
        .iter()
        .find(|m| m.id == id)
        .or_else(|| mints.iter().max_by_key(|m| m.balance))
}

/// Shown once there's more than one mint to pick from.
fn mint_picker(state: &Wallet, current: Option<&MintState>) -> Markup {
    html! {
        @if state.mints.len() > 1 {
            label for="scruple-mint" { "Mint" }
            select id="scruple-mint" name="mint" {
                @for m in &state.mints {
                    option value=(m.id) selected[current.is_some_and(|c| c.id == m.id)] {
                        (m.host()) " · " (grains(m.balance))
                    }
                }
            }
        }
    }
}

fn amount_field(value: &str) -> Markup {
    html! {
        label for="scruple-amount" { "Amount in grains" }
        input id="scruple-amount" type="text" name="amount" inputmode="numeric" autocomplete="off" required
            maxlength="16" value=(value) autofocus;
    }
}

fn send_view(app: &App, f: &MoveForm, error: Option<&str>) -> Response {
    let state = app.core.scruple().state();
    let ecash = f.as_ecash();
    let mint = pick(&state, &f.mint);
    let once = app.zap_codes.lock().unwrap().keep_or_issue(&f.once);
    let body = html! {
        (way_tabs("/wallet/scruple/send", ecash))
        form method="post" action="/wallet/scruple/send" {
            input type="hidden" name="once" value=(once);
            @if ecash { input type="hidden" name="way" value="ecash"; }
            (amount_field(&f.amount))
            (mint_picker(&state, mint))
            @if ecash {
                p class="settings-hint" {
                    "Makes a piece of text that is the money. Whoever pastes it into their Scruple wallet first gets it."
                }
            } @else {
                label for="scruple-address" { "Scruple address" }
                input id="scruple-address" type="text" name="address" value=(f.address) required
                    autocomplete="off" autocapitalize="none" spellcheck="false";
                @if let Some(m) = mint {
                    p class="settings-hint" {
                        "At least " (grains(m.min_withdrawal)) ". Up to " (grouped(m.withdrawal_fee))
                        " more pay network fees. More of your balance can be held until the payment is sent, and what isn't used comes back."
                    }
                }
            }
            (error_line(error))
            button type="submit" class="primary" disabled[mint.is_none()] {
                @if ecash { "Create eCash" } @else { "Send" }
            }
        }
        p class="settings-hint centered" { "Balance " (grains(mint.map_or(0, |m| m.balance))) }
        @if mint.is_none() { p class="inline-error" { (problem(Problem::Unreachable)) } }
    };
    let url = if ecash {
        "/wallet/scruple/send?way=ecash"
    } else {
        "/wallet/scruple/send"
    };
    show(app, "Send", url, HOME, body)
}

/// GET /wallet/scruple/send.
pub async fn send_page(
    State(app): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<WayQuery>,
) -> Response {
    if !opened(&app).await.is_open() {
        return go(&headers, HOME);
    }
    let f = MoveForm {
        way: q.way,
        ..Default::default()
    };
    send_view(&app, &f, None)
}

#[derive(Deserialize)]
pub struct WayQuery {
    #[serde(default)]
    way: String,
}

const NOT_AN_AMOUNT: &str = "How many grains? A whole number.";

/// POST /wallet/scruple/send. Each page sends once.
pub async fn send(
    State(app): State<Shared>,
    headers: HeaderMap,
    Form(f): Form<MoveForm>,
) -> Response {
    let leave = |why: &str| {
        app.flash(Flash::Error(why.into()));
        go(&headers, HOME)
    };
    // Before anything else, or what comes back would have a new code.
    let code = app.zap_codes.lock().unwrap().look(&f.once);
    if let Some(why) = code.refused(STARTED, OUT_OF_DATE) {
        return leave(why);
    }
    let Some(amount) = whole_number(&f.amount) else {
        return send_view(&app, &f, Some(NOT_AN_AMOUNT));
    };
    if !f.as_ecash() && !app.core.scruple().is_address(&f.address) {
        return send_view(&app, &f, Some(problem(Problem::BadAddress)));
    }
    let state = opened(&app).await;
    let Some(mint) = pick(&state, &f.mint).map(|m| m.id.clone()) else {
        return send_view(&app, &f, Some(problem(Problem::Unreachable)));
    };
    if app.scruple_work.lock().unwrap().doing.is_some() {
        return send_view(&app, &f, Some(BUSY));
    }
    let code = app.zap_codes.lock().unwrap().take(&f.once);
    if let Some(why) = code.refused(STARTED, OUT_OF_DATE) {
        return leave(why);
    }
    let core = app.core.clone();
    let (ecash, address) = (f.as_ecash(), f.address.trim().to_string());
    let doing = if ecash { "Creating…" } else { "Sending…" };
    let sent = run(&app, doing, async move {
        if ecash {
            core.scruple().send_token(amount, &mint).await
        } else {
            core.scruple().withdraw(&address, amount, &mint).await
        }
        .map_err(problem)
    })
    .await;
    match sent {
        Ran::Done(r) => go(&headers, &payment_url(&r.id)),
        // It may have left the wallet: the payments say, not this page.
        Ran::Failed(why) if why == problem(Problem::Unfinished) => leave(&why),
        Ran::Failed(why) => {
            app.zap_codes.lock().unwrap().release(&f.once);
            send_view(&app, &f, Some(&why))
        }
        Ran::Slow => go(&headers, HOME),
        Ran::Busy => {
            app.zap_codes.lock().unwrap().release(&f.once);
            send_view(&app, &f, Some(BUSY))
        }
    }
}

fn receive_view(app: &App, f: &MoveForm, error: Option<&str>) -> Response {
    let state = app.core.scruple().state();
    let ecash = f.as_ecash();
    let mint = pick(&state, &f.mint);
    let body = html! {
        (way_tabs("/wallet/scruple/receive", ecash))
        form method="post" action="/wallet/scruple/receive" {
            @if ecash {
                input type="hidden" name="way" value="ecash";
                label for="scruple-token" { "eCash. It starts with scash." }
                textarea id="scruple-token" name="token" rows="4" required autocomplete="off"
                    autocapitalize="none" spellcheck="false" { (*f.token) }
                (error_line(error))
                button type="submit" class="primary" { "Receive" }
            } @else {
                (amount_field(&f.amount))
                (mint_picker(&state, mint))
                @if let Some(m) = mint {
                    p class="settings-hint" {
                        "At least " (grains(m.min_deposit)) ". Send exactly this amount to the address you get."
                    }
                }
                (error_line(error))
                button type="submit" class="primary" disabled[mint.is_none()] { "Get an address" }
            }
        }
    };
    let url = if ecash {
        "/wallet/scruple/receive?way=ecash"
    } else {
        "/wallet/scruple/receive"
    };
    show(app, "Receive", url, HOME, body)
}

/// GET /wallet/scruple/receive.
pub async fn receive_page(
    State(app): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<WayQuery>,
) -> Response {
    if !opened(&app).await.is_open() {
        return go(&headers, HOME);
    }
    let f = MoveForm {
        way: q.way,
        amount: "1000000".into(),
        ..Default::default()
    };
    receive_view(&app, &f, None)
}

/// POST /wallet/scruple/receive: an address for a deposit, or eCash.
pub async fn receive(
    State(app): State<Shared>,
    headers: HeaderMap,
    Form(f): Form<MoveForm>,
) -> Response {
    let core = app.core.clone();
    if f.as_ecash() {
        let token = f.token.clone();
        let got = run(&app, "Receiving…", async move {
            core.scruple().receive_token(&token).await.map_err(problem)
        })
        .await;
        return match got {
            Ran::Done(n) => {
                app.flash(Flash::Ok(format!("{} received.", grains(n))));
                go(&headers, HOME)
            }
            Ran::Failed(why) => receive_view(&app, &f, Some(&why)),
            Ran::Slow => go(&headers, HOME),
            Ran::Busy => receive_view(&app, &f, Some(BUSY)),
        };
    }
    let state = opened(&app).await;
    let Some(mint) = pick(&state, &f.mint) else {
        return receive_view(&app, &f, Some(problem(Problem::Unreachable)));
    };
    let Some(amount) = whole_number(&f.amount) else {
        return receive_view(&app, &f, Some(NOT_AN_AMOUNT));
    };
    if amount < mint.min_deposit {
        let why = format!("At least {}.", grains(mint.min_deposit));
        return receive_view(&app, &f, Some(&why));
    }
    let id = mint.id.clone();
    let asked = run(&app, "Getting an address…", async move {
        core.scruple()
            .request_deposit(amount, &id)
            .await
            .map_err(problem)
    })
    .await;
    match asked {
        Ran::Done(r) => go(&headers, &payment_url(&r.id)),
        Ran::Failed(why) => receive_view(&app, &f, Some(&why)),
        Ran::Slow => go(&headers, HOME),
        Ran::Busy => receive_view(&app, &f, Some(BUSY)),
    }
}

// --- payments --------------------------------------------------------------------

fn payment_url(id: &str) -> String {
    let q = serde_urlencoded::to_string([("id", id)]).unwrap_or_default();
    format!("/wallet/scruple/payment?{q}")
}

fn record_list<'a>(app: &App, records: impl Iterator<Item = &'a Record>) -> Markup {
    html! {
        ul class="scruple-payments" {
            @for r in records {
                @let when = render::full_time(Timestamp::from(r.created_at));
                li {
                    a href=(payment_url(&r.id)) {
                        @match r.kind {
                            RecordKind::ZapSent | RecordKind::ZapReceived => (crate::payto::mark("lightning")),
                            _ => (mark()),
                        }
                        span class="what" {
                            span { (title(app, r)) }
                            span class={ "settings-hint" @if r.is_undelivered() { " late" } } {
                                (status(r).unwrap_or(&when))
                            }
                        }
                        // Muted: not in the balance, or not any more.
                        span class={ "amount" @if r.status != RecordStatus::Done { " muted" } } {
                            (signed_amount(r)) span class="visually-hidden" { " grains" }
                        }
                    }
                }
            }
        }
    }
}

/// GET /wallet/scruple/payments.
pub async fn payments(State(app): State<Shared>, headers: HeaderMap) -> Response {
    let state = opened(&app).await;
    if !state.is_open() {
        return go(&headers, HOME);
    }
    want_profiles(&app, &state);
    let body = record_list(&app, shown(&state.records));
    show(&app, "Payments", "/wallet/scruple/payments", HOME, body)
}

#[derive(Deserialize)]
pub struct PaymentForm {
    #[serde(default)]
    id: String,
}

fn payment_view(app: &App, id: &str, error: Option<&str>) -> Response {
    let (title, body) = payment_body(app, id, error);
    show(app, &title, &payment_url(id), HOME, body)
}

/// A payment's title and page.
fn payment_body(app: &App, id: &str, error: Option<&str>) -> (String, Markup) {
    let url = payment_url(id);
    let state = app.core.scruple().state();
    let Some(r) = state.record(id) else {
        let body =
            html! { p class="settings-hint" { "This payment isn't in your wallet any more." } };
        return ("Payment".into(), body);
    };
    let waiting = r.is_pending();
    let copy = copyable(r);
    let says = match r.kind {
        RecordKind::Deposit if waiting => Some(
            "Send the exact amount to this address. It shows up here once the network confirms it.",
        ),
        RecordKind::Withdrawal if waiting => Some(
            "The mint sends this in batches, so it can take a while. Fees that aren't used come back.",
        ),
        RecordKind::TokenSent if r.token.is_some() => Some(
            "Anyone who sees this can take the money. If nobody has used it, you can paste it under Receive to get it back.",
        ),
        // Trying again just said it.
        _ if r.is_undelivered() && error.is_none() => Some(if r.is_elsewhere() {
            "Delivered to public relays, but not to theirs yet, so they may not see it. Satori keeps trying for a week."
        } else if r.zap.as_ref().is_none_or(|z| z.signed.is_none()) {
            "The money is set aside, but the zap wasn't signed yet."
        } else {
            "The money is set aside, but no relay took the zap yet."
        }),
        _ => None,
    };
    let again = r.is_waiting_for_mint();
    let body = html! {
        div class="scruple-payment" id="scruple-payment" {
            (look_again(&url, "scruple-payment", again.then_some(10)))
            (balance(r.amount))
            p class="settings-hint" {
                (render::full_time(Timestamp::from(r.created_at)))
                @if let Some(s) = status(r) { " · " (s) }
            }
            @if !r.message.is_empty() { p { (r.message) } }
            @if let Some(text) = copy {
                @if r.kind != RecordKind::Withdrawal && text.len() <= MAX_QR_LEN {
                    div class="pay-card" { div class="qr" { (shell::qr_svg(text)) } }
                }
                p class="pay-full" { code { (text) } }
            }
            @if let Some(s) = says { p class="settings-hint" { (s) } }
            (error_line(error))
            div class="scruple-buttons" {
                @if let Some(text) = copy {
                    button type="button" class="needs-js" h-copy=(text) data-copy="text" {
                        @if r.kind == RecordKind::TokenSent { "Copy eCash" } @else { "Copy address" }
                    }
                }
                @if r.kind == RecordKind::TokenSent && waiting && r.token.is_some() {
                    form method="post" action="/wallet/scruple/shared" {
                        button type="submit" name="id" value=(r.id) { "I've shared it" }
                    }
                }
                @if r.is_undelivered() {
                    form method="post" action="/wallet/scruple/retry" {
                        button type="submit" class="primary" name="id" value=(r.id) { "Try again" }
                    }
                }
            }
            @if again { noscript { p { a href=(url) { "Check again" } } } }
        }
    };
    (title(app, r), body)
}

/// GET /wallet/scruple/payment?id=.
pub async fn payment(
    State(app): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<PaymentForm>,
) -> Response {
    let state = opened(&app).await;
    if !state.is_open() {
        return go(&headers, HOME);
    }
    if state.record(&q.id).is_some_and(Record::is_waiting_for_mint) {
        check(&app);
    }
    // Looking for news by itself: no whole page, which would take a message
    // meant for another.
    if shell::is_fragment_request(&headers) {
        return private(shell::fragment(payment_body(&app, &q.id, None).1));
    }
    payment_view(&app, &q.id, None)
}

/// POST /wallet/scruple/shared: the eCash was handed over.
pub async fn shared(State(app): State<Shared>, Form(f): Form<PaymentForm>) -> Response {
    let done = soon(app.core.scruple().mark_shared(&f.id)).await;
    payment_view(&app, &f.id, done.err())
}

/// POST /wallet/scruple/retry: deliver a zap that was paid for. It's always
/// the same zap, so this never pays again.
pub async fn retry(
    State(app): State<Shared>,
    headers: HeaderMap,
    Form(f): Form<PaymentForm>,
) -> Response {
    let Some(busy) = Zapping::start(&app) else {
        return payment_view(&app, &f.id, Some(BUSY));
    };
    let tried = busy.until(app.core.retry_scruple(f.id.clone()));
    let shared = app.clone();
    let url = payment_url(&f.id);
    let work = async move {
        match tried.await.unwrap_or(Err(Problem::Other)) {
            Ok(()) => payment_view(&shared, &f.id, None),
            Err(p) => payment_view(&shared, &f.id, Some(problem(p))),
        }
    };
    signer::work(&app, work, Box::new(move |_| go(&headers, &url))).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use satori_core::scruple::wallet;

    fn record(kind: RecordKind, status: RecordStatus) -> Record {
        let mut r = Record::new("id".into(), kind, 1_500, 0);
        r.status = status;
        r
    }

    #[test]
    fn payments_say_where_they_are() {
        use RecordKind::*;
        use RecordStatus::*;
        assert_eq!(status(&record(ZapSent, Done)), None);
        assert_eq!(status(&record(ZapSent, Failed)), Some("Didn't go through"));
        assert_eq!(status(&record(Deposit, Failed)), Some("Failed"));
        let mut paid = record(ZapSent, Pending);
        paid.token = Some("scashA".into());
        assert_eq!(status(&paid), Some("Not delivered yet"));
        assert_eq!(signed_amount(&paid), "-1,500");
        assert_eq!(signed_amount(&record(Deposit, Done)), "+1,500");
    }

    #[test]
    fn only_money_that_can_be_used_or_an_address_is_offered_to_copy() {
        let mut deposit = record(RecordKind::Deposit, RecordStatus::Pending);
        deposit.address = Some("xsl1".into());
        assert!(copyable(&deposit).is_some());
        deposit.status = RecordStatus::Done;
        assert_eq!(copyable(&deposit), None);
        let mut zap = record(RecordKind::ZapSent, RecordStatus::Pending);
        zap.token = Some("scashA".into());
        assert_eq!(copyable(&zap), None);
        let mut sent = record(RecordKind::TokenSent, RecordStatus::Pending);
        assert_eq!(copyable(&sent), None);
        sent.token = Some("scashA".into());
        assert_eq!(copyable(&sent), Some("scashA"));
    }

    /// You said yes to losing what the page showed, not something else.
    #[test]
    fn a_wallet_that_changed_is_not_the_one_you_saw() {
        let state = Wallet {
            exists: true,
            key: Some("key".into()),
            balance: 12_000,
            ..Wallet::default()
        };
        let changes: [fn(&mut Wallet); 5] = [
            |s| s.key = Some("other".into()),
            |s| s.balance += 1,
            |s| s.leaving += 1,
            |s| s.unfinished += 1,
            |s| {
                let r = record(RecordKind::Withdrawal, RecordStatus::Pending);
                s.records = Arc::new(vec![r]);
            },
        ];
        for (i, change) in changes.iter().enumerate() {
            let mut now = state.clone();
            assert_eq!(seen(&now), seen(&state));
            change(&mut now);
            assert_ne!(seen(&now), seen(&state), "change {i}");
        }
    }

    #[test]
    fn deleting_says_what_happens_to_zaps_to_you() {
        let says = |receiving| {
            delete_warning(&Wallet {
                receiving,
                ..Wallet::default()
            })
            .contains("no longer zap you")
        };
        assert!(says(Receiving::On) && says(Receiving::Unknown));
        assert!(!says(Receiving::Off) && !says(Receiving::AnotherWallet));
    }

    /// It has to be inside what it replaces, or it would never stop.
    #[test]
    fn looking_again_stops_when_there_is_nothing_to_wait_for() {
        assert_eq!(look_again(HOME, "scruple", None).into_string(), "");
        let slow = look_again(HOME, "scruple", Some(10)).into_string();
        let fast = look_again(HOME, "scruple", Some(2)).into_string();
        assert!(slow.contains("scruple-again-10") && fast.contains("scruple-again-2\""));
    }

    #[test]
    fn deleting_says_what_would_be_lost() {
        let mut state = Wallet {
            exists: true,
            key: Some("key".into()),
            balance: 12_000,
            ..Wallet::default()
        };
        let text = delete_warning(&state);
        assert!(text.contains("12,000 grains") && !text.contains("finished"));
        state.records =
            std::sync::Arc::new(vec![record(RecordKind::Withdrawal, RecordStatus::Pending)]);
        assert!(delete_warning(&state).contains("1 payment isn't finished"));
        state.key = None;
        assert!(delete_warning(&state).contains("can't say how much"));
    }

    #[test]
    fn words_are_counted_the_way_the_wallet_reads_them() {
        for text in ["abandon  zoo,\n able", "", "1. Abandon 2. ZOO"] {
            assert_eq!(word_count(text), wallet::words(text).len(), "{text:?}");
        }
    }

    #[test]
    fn words_over_plain_http_come_with_a_warning() {
        let at = |host: &'static str| {
            let mut h = HeaderMap::new();
            h.insert("host", HeaderValue::from_static(host));
            h
        };
        for safe in [
            "localhost:8787",
            "127.0.0.1:8787",
            "[::1]:8787",
            "abc.onion",
            "100.101.102.103:8787",
            "satori.tail1234.ts.net",
        ] {
            assert!(!is_exposed(&at(safe)), "{safe}");
        }
        for exposed in [
            "192.168.1.5:8787",
            "satori.example.com",
            "localhost.evil.com",
        ] {
            assert!(is_exposed(&at(exposed)), "{exposed}");
        }
        let mut proxied = at("satori.example.com");
        proxied.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        assert!(!is_exposed(&proxied));
    }

    #[test]
    fn amounts_say_their_unit() {
        assert_eq!(grains(1), "1 grain");
        assert_eq!(grains(10_000), "10,000 grains");
        assert_eq!(unit(10_000), "grains · 0.0001 XSL");
    }
}
