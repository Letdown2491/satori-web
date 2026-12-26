//! The zap sheet (#55), satori-desktop's docs/design.md, "Zaps and
//! wallets": a tab for each way to pay someone, the amount as the big
//! number, the saved amounts, a message with who can see the zap, and one
//! button that says what it does. For a post, or for a person.
//!
//! It's a page, so it works without JavaScript: the tabs, the saved
//! amounts and the pencil submit the form back to the sheet, keeping what
//! you typed. helm.js adds one thing, the button's amount as you type.
//!
//! Money goes out once per sheet. Each one carries a code of its own, and
//! a code pays a single time, so pressing Zap twice, or sending the form
//! again from the browser's history, can't pay twice.

use std::collections::VecDeque;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::manager::{FeedEvent, Profile};
use satori_core::nip::payto::{self, PaymentTarget};
use satori_core::wallet::{self, MESSAGE_CAP, Status, ZapPrivacy};
use serde::Deserialize;

use crate::form::Form;
use crate::pages::actions;
use crate::pages::post::note_id;
use crate::pages::profile::{self, parse_person};
use crate::pages::settings::{self, PRESET_CAP, ZapPreset};
use crate::render::{self, grouped, sats, sentence};
use crate::shell::{self, Icon, Nav, icon};
use crate::signer::{self, Outcome};
use crate::state::{App, Flash, Shared};

/// The most a zap can send, as desktop's field allows.
const MAX_SATS: u64 = 100_000_000;
/// Above this the sheet asks once more, as desktop and Android do.
const ASK_ABOVE: u64 = 10_000;
/// How long the sheet waits for what the relays know about someone new,
/// and how long the second look does, while the sheet is already showing.
const FIRST_LOOK: Duration = Duration::from_millis(800);
const SECOND_LOOK: Duration = Duration::from_secs(10);
/// How long an address waits for a newer one.
const NEWER_LOOK: Duration = Duration::from_secs(4);
const NOT_AN_AMOUNT: &str = "How many sats? A whole number, up to 100,000,000.";

/// An amount typed into the sheet, in whole sats.
pub fn amount(text: &str) -> Option<u64> {
    let digits: String = text
        .chars()
        .filter(|c| !matches!(c, ',' | ' ' | '_'))
        .collect();
    digits
        .parse::<u64>()
        .ok()
        .filter(|n| (1..=MAX_SATS).contains(n))
}

// --- one payment per sheet ---------------------------------------------------

/// How many codes are remembered. One person uses the server, so this is
/// days of sheets.
const CODES: usize = 256;

/// The sheets' codes: those shown and not used, and those that paid.
#[derive(Default)]
pub struct Codes {
    shown: VecDeque<String>,
    used: VecDeque<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Code {
    /// This sheet may send, now and never again.
    Fresh,
    Used,
    /// From before a restart, or very old. It may have been used.
    Unknown,
}

fn keep(list: &mut VecDeque<String>, code: String) {
    if list.len() == CODES {
        list.pop_front();
    }
    list.push_back(code);
}

impl Codes {
    fn issue(&mut self) -> String {
        let code = format!("{:032x}", rand::random::<u128>());
        keep(&mut self.shown, code.clone());
        code
    }

    /// The same code while a sheet asks or complains, so all its steps
    /// together pay once. A new one if it was used.
    fn keep_or_issue(&mut self, code: &str) -> String {
        if self.shown.iter().any(|c| c == code) {
            return code.to_string();
        }
        self.issue()
    }

    /// What a code is, without using it.
    fn look(&self, code: &str) -> Code {
        if self.used.iter().any(|c| c == code) {
            Code::Used
        } else if self.shown.iter().any(|c| c == code) {
            Code::Fresh
        } else {
            Code::Unknown
        }
    }

    fn take(&mut self, code: &str) -> Code {
        if self.look(code) == Code::Used {
            return Code::Used;
        }
        match self.shown.iter().position(|c| c == code) {
            Some(i) => {
                self.shown.remove(i);
                keep(&mut self.used, code.to_string());
                Code::Fresh
            }
            None => Code::Unknown,
        }
    }
}

// --- who it's for ------------------------------------------------------------

/// A post, or a person.
pub enum Target {
    Post(Box<Event>),
    Person(PublicKey),
}

impl Target {
    fn who(&self) -> PublicKey {
        match self {
            Target::Post(ev) => ev.pubkey,
            Target::Person(pk) => *pk,
        }
    }

    /// The post's or the person's page.
    fn home(&self) -> String {
        match self {
            Target::Post(ev) => format!("/e/{}", note_id(&ev.id)),
            Target::Person(pk) => format!("/p/{}", render::npub(pk)),
        }
    }

    fn sheet(&self) -> String {
        format!("{}/zap", self.home())
    }

    /// Read back what `home` wrote.
    async fn find(app: &App, home: &str) -> Option<Target> {
        if let Some(id) = home.strip_prefix("/e/") {
            let ev = actions::find(app, id).await?;
            return Some(Target::Post(Box::new(ev)));
        }
        parse_person(home.strip_prefix("/p/")?).map(Target::Person)
    }
}

/// What's known about paying them.
#[derive(Clone)]
struct Ways {
    name: String,
    /// Their profile was found, so no address means they have none.
    known: bool,
    address: Option<String>,
    /// How many people this post splits its zaps between.
    split: usize,
    /// Payment targets, without the one that is the zap address.
    others: Vec<PaymentTarget>,
    /// The relays haven't said yet whether they have any.
    looking: bool,
}

/// Their profile, from the store or the relays.
async fn profile_of(app: &App, who: PublicKey) -> Option<Profile> {
    if let Some(p) = app.core.profile_of(&who) {
        return Some(p);
    }
    let mut rx = app.core.ensure_profiles(vec![who]);
    while let Some(ev) = rx.recv().await {
        if let FeedEvent::Profiles(ps) = ev
            && let Some(p) = ps.into_iter().find(|p| p.pubkey == who)
        {
            return Some(p);
        }
    }
    app.core.profile_of(&who)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Lightning,
    Other,
}

impl Ways {
    /// `late` gives the relays longer, for a page that's already showing.
    async fn of(app: &App, target: &Target, late: bool) -> Ways {
        let who = target.who();
        let wait = if late { SECOND_LOOK } else { FIRST_LOOK };
        let (found, targets) = tokio::join!(
            tokio::time::timeout(wait, profile_of(app, who)),
            tokio::time::timeout(wait, app.core.payment_targets(who)),
        );
        let found = found.ok().flatten();
        let looking = found.is_none() || targets.is_err();
        let address = found
            .as_ref()
            .map(|p| p.lud.trim().to_string())
            .filter(|l| !l.is_empty());
        let others = targets
            .unwrap_or_default()
            .into_iter()
            .take(payto::MAX_TARGETS)
            .filter(|t| !payto::duplicates_zap_address(t, address.as_deref()))
            .collect();
        Ways {
            name: match &found {
                Some(p) if !p.name.is_empty() => p.name.clone(),
                _ => render::short_key(&who),
            },
            known: found.is_some(),
            address,
            split: match target {
                Target::Post(ev) => wallet::zap_splits(ev).len(),
                Target::Person(_) => 0,
            },
            others,
            looking,
        }
    }

    fn lightning(&self) -> bool {
        self.address.is_some() || self.split > 0
    }

    /// The tab to show: the one asked for if they take it, else the first.
    fn open(&self, asked: &str) -> Option<Tab> {
        let (lightning, other) = (self.lightning(), !self.others.is_empty());
        match asked {
            "other" if other => Some(Tab::Other),
            _ if lightning => Some(Tab::Lightning),
            _ if other => Some(Tab::Other),
            _ => None,
        }
    }
}

// --- the sheet ---------------------------------------------------------------

/// What you typed, carried through every step of the sheet.
#[derive(Deserialize, Default, Clone)]
pub struct Typed {
    #[serde(default)]
    sats: String,
    #[serde(default)]
    message: String,
    /// "1": sign the request with a throwaway key.
    #[serde(default)]
    anon: String,
    /// The sheet's code, good for one payment.
    #[serde(default)]
    once: String,
}

impl Typed {
    fn anonymous(&self) -> bool {
        self.anon == "1"
    }

    fn hidden(&self) -> Markup {
        html! {
            input type="hidden" name="sats" value=(self.sats);
            input type="hidden" name="message" value=(self.message);
            input type="hidden" name="anon" value=(self.anon);
        }
    }
}

#[derive(Deserialize, Default)]
pub struct SheetQuery {
    #[serde(default)]
    sats: Option<String>,
    #[serde(default)]
    message: String,
    #[serde(default)]
    anon: String,
    /// A saved amount, which replaces the field's.
    #[serde(default)]
    pick: Option<u64>,
    #[serde(default)]
    tab: String,
    /// The payment target to open, by its place in the list.
    #[serde(default)]
    pay: Option<usize>,
    /// The saved amounts, to edit.
    #[serde(default)]
    edit: Option<String>,
    /// Give the relays longer to say how they can be paid.
    #[serde(default)]
    late: Option<String>,
}

/// What the sheet's button is doing.
enum Step<'a> {
    Ready,
    /// Asking about a large amount.
    Sure(u64),
    Problem(&'a str),
    Note(&'a str),
}

/// GET /e/{id}/zap: the sheet, for a post.
pub async fn post_page(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<SheetQuery>,
) -> Response {
    match actions::find(&app, &id).await {
        Some(ev) => page(&app, Target::Post(Box::new(ev)), q).await,
        None => actions::gone(),
    }
}

/// GET /p/{id}/zap: the sheet, for a person.
pub async fn person_page(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<SheetQuery>,
) -> Response {
    match parse_person(&id) {
        Some(pk) => page(&app, Target::Person(pk), q).await,
        None => profile::not_found(),
    }
}

async fn page(app: &App, target: Target, mut q: SheetQuery) -> Response {
    // Freshly opened: ask the wallet for its balance, without waiting.
    if q.sats.is_none() {
        app.core.refresh_wallet_balance();
    }
    let prefs = settings::prefs();
    let mut typed = Typed {
        sats: q.sats.unwrap_or_else(|| prefs.instant_sats().to_string()),
        message: q.message,
        anon: q.anon,
        ..Default::default()
    };
    if let Some(pick) = q.pick {
        pick_saved(&mut typed, pick, &prefs.presets());
    }
    // These fields arrive in an address, which Form's check doesn't read.
    let secret = [&typed.sats, &typed.message]
        .into_iter()
        .any(|t| satori_core::tripwire::has_private_key(t));
    if secret {
        typed.sats = prefs.instant_sats().to_string();
        typed.message.clear();
    }
    // An address about to be paid is checked for a newer one first. A new
    // list may be in another order, so you choose from it again.
    if q.pay.is_some() {
        let newer = app.core.refresh_payment_targets(target.who());
        if let Ok(Some(_)) = tokio::time::timeout(NEWER_LOOK, newer).await {
            q.pay = None;
            q.tab = "other".into();
        }
    }
    let ways = Ways::of(app, &target, q.late.is_some()).await;
    if q.edit.is_some() {
        return editor_page(app, &target, &typed, secret.then_some(Err(KEY_TAKEN_OUT)));
    }
    if let (Some(t), false) = (q.pay.and_then(|i| ways.others.get(i)), secret) {
        return target_page(app, &target, &ways, &typed, t);
    }
    let step = if secret {
        Step::Problem(KEY_TAKEN_OUT)
    } else {
        Step::Ready
    };
    // Asked with more time and still no answer: say so, don't ask again.
    let ways = Ways {
        looking: ways.looking && q.late.is_none(),
        known: ways.known && !(ways.looking && q.late.is_some()),
        ..ways
    };
    sheet(app, &target, &ways, &typed, &q.tab, step)
}

const KEY_TAKEN_OUT: &str = "That looked like a private key (nsec…), so it was taken out. It was in this page's address, so clear it from your browser's history too. Never share it with anyone.";

/// A saved amount fills the field. Its message fills an empty one, or
/// replaces another saved amount's, but never what you wrote.
fn pick_saved(typed: &mut Typed, pick: u64, saved: &[ZapPreset]) {
    typed.sats = pick.to_string();
    let from_saved = saved
        .iter()
        .any(|p| !p.message.is_empty() && p.message == typed.message);
    if typed.message.trim().is_empty() || from_saved {
        typed.message = saved
            .iter()
            .find(|p| p.sats == pick)
            .map(|p| p.message.clone())
            .unwrap_or_default();
    }
}

fn sheet(
    app: &App,
    target: &Target,
    ways: &Ways,
    typed: &Typed,
    tab: &str,
    step: Step,
) -> Response {
    let base = target.sheet();
    let tab = ways.open(tab);
    let name = &ways.name;
    let title = match tab {
        Some(Tab::Other) => format!("Pay {name}"),
        // Its zaps may not go to the author at all.
        _ if ways.split > 0 => "Zap this post".into(),
        _ => format!("Zap {name}"),
    };
    let both = ways.lightning() && !ways.others.is_empty();
    let body = html! {
        div id="zap-sheet" class="zap-sheet" {
            @match tab {
                Some(Tab::Lightning) if ways.split > 0 => p class="zap-under" {
                    "This post splits its zaps between " (counted(ways.split, "person", "people"))
                },
                Some(Tab::Lightning) => @if let Some(a) = &ways.address {
                    p class="zap-under" {
                        (crate::payto::copy_line(a, a, &format!("/p/{}/copy/zap", render::npub(&target.who()))))
                    }
                },
                Some(Tab::Other) => p class="zap-under" {
                    (counted(ways.others.len(), "other way to pay", "other ways to pay"))
                },
                None => {}
            }
            @if let Some(open) = tab {
                form id="zap-form" method="post" action=(base) {
                    @if open == Tab::Lightning {
                        // The default button, so Enter in a field zaps
                        // rather than changing the tab.
                        button type="submit" class="visually-hidden" tabindex="-1" aria-hidden="true" { "Zap" }
                    }
                    (tabs(&base, open, both, ways.looking))
                    @match open {
                        Tab::Lightning => (lightning(app, target, typed, step)),
                        Tab::Other => (other(&base, ways, typed)),
                    }
                }
            } @else if ways.looking {
                div class="zap-none" role="status" h-get={ (base) "?late=1" } h-trigger="load"
                    h-select="#zap-sheet" h-target="#zap-sheet" h-swap="inner" h-push-url="false" {
                    "Looking for ways to pay…"
                    noscript { p { a href={ (base) "?late=1" } { "Look again" } } }
                }
            } @else {
                p class="zap-none" role="status" {
                    @if ways.known { (name) " hasn't set up a way to be zapped yet." }
                    @else {
                        "Couldn't find out how to zap " (name) ", because too few relays answered. "
                        a href={ (base) "?late=1" } { "Try again" }
                    }
                }
            }
        }
    };
    show(app, target, &title, body)
}

/// The tabs, when there are two. They're buttons of the form, so they keep
/// what you typed. While the relays are still looking for other ways to
/// pay, the tabs follow by themselves.
fn tabs(base: &str, open: Tab, both: bool, looking: bool) -> Markup {
    let tab = |tab: Tab, value: &str, label: Markup| {
        html! {
            button type="submit" formaction=(base) formmethod="get" formnovalidate name="tab" value=(value)
                aria-current=[(tab == open).then_some("true")] { (label) }
        }
    };
    html! {
        div id="zap-tabs" h-get=[looking.then(|| format!("{base}/tabs{}", if open == Tab::Other { "?tab=other" } else { "" }))] h-trigger=[looking.then_some("load")]
            h-target=[looking.then_some("#zap-tabs")] h-swap=[looking.then_some("outer")] h-push-url=[looking.then_some("false")] {
            @if both {
                div class="segments" role="group" aria-label="Ways to pay" {
                    (tab(Tab::Lightning, "lightning", html! { (icon(Icon::Zap)) "Lightning" }))
                    (tab(Tab::Other, "other", html! { "Other" }))
                }
            } @else if looking {
                noscript {
                    button type="submit" class="quiet" formaction=(base) formmethod="get" formnovalidate name="late" value="1" {
                        "Look for other ways to pay"
                    }
                }
            }
        }
    }
}

/// GET /e/{id}/zap/tabs and /p/{id}/zap/tabs: the tabs, once the relays
/// have answered.
async fn late_tabs(app: &App, target: Target, q: TabQuery) -> Response {
    let ways = Ways::of(app, &target, true).await;
    let both = ways.lightning() && !ways.others.is_empty();
    let open = match q.tab.as_str() {
        "other" => Tab::Other,
        _ => Tab::Lightning,
    };
    shell::fragment(tabs(&target.sheet(), open, both, false))
}

/// The tab that's open while the others load.
#[derive(Deserialize)]
pub struct TabQuery {
    #[serde(default)]
    tab: String,
}

pub async fn post_tabs(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<TabQuery>,
) -> Response {
    match actions::find(&app, &id).await {
        Some(ev) => late_tabs(&app, Target::Post(Box::new(ev)), q).await,
        None => actions::gone(),
    }
}

pub async fn person_tabs(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<TabQuery>,
) -> Response {
    match parse_person(&id) {
        Some(pk) => late_tabs(&app, Target::Person(pk), q).await,
        None => profile::not_found(),
    }
}

fn lightning(app: &App, target: &Target, typed: &Typed, step: Step) -> Markup {
    let base = target.sheet();
    match app.core.wallet().status() {
        Status::Ready(_) => fields(app, &base, typed, step),
        Status::Connecting => html! {
            (typed.hidden())
            div class="zap-setup" role="status"
                h-get=(base) h-trigger="every 2s" h-include="#zap-form" h-select="#zap-sheet"
                h-target="#zap-sheet" h-swap="inner" h-push-url="false" {
                p { "Reaching your wallet…" }
                noscript { button type="submit" formaction=(base) formmethod="get" { "Check again" } }
            }
        },
        Status::Disconnected => html! {
            (typed.hidden())
            div class="zap-setup" {
                (icon(Icon::Zap))
                h2 { "Wallet not connected" }
                @if let Step::Problem(p) = step { p class="inline-error" role="alert" { (p) } }
                p { "Connect a Lightning wallet to send zaps." }
                a class="button primary" href="/wallet" { "Connect a wallet" }
            }
        },
    }
}

fn fields(app: &App, base: &str, typed: &Typed, step: Step) -> Markup {
    let now = amount(&typed.sats);
    html! {
        input type="hidden" name="from" value="sheet";
        input type="hidden" name="once" value=(app.zap_codes.lock().unwrap().keep_or_issue(&typed.once));
        div class="zap-hero" {
            label for="zap-sats" class="visually-hidden" { "Amount, in sats" }
            input id="zap-sats" type="text" name="sats" inputmode="numeric" autocomplete="off" required
                maxlength="16" value=(typed.sats) autofocus aria-describedby="zap-problem";
            span aria-hidden="true" { "sats" }
        }
        div class="zap-saved" {
            (pills(now, false))
            button type="submit" class="quiet zap-pencil" formaction=(base) formmethod="get" formnovalidate
                name="edit" value="1" aria-label="Edit saved amounts" title="Edit saved amounts" { (icon(Icon::Pen)) }
        }
        label for="zap-message" class="visually-hidden" { "Message" }
        input id="zap-message" type="text" name="message" maxlength=(MESSAGE_CAP)
            placeholder="Add a message (optional)" value=(typed.message) autocomplete="off";
        fieldset class="zap-seen" {
            legend class="visually-hidden" { "Who can see it" }
            div class="segments" {
                label { input type="radio" name="anon" value="" checked[!typed.anonymous()]; "Public" }
                label { input id="zap-anon" type="radio" name="anon" value="1" checked[typed.anonymous()]; "Anonymous" }
            }
            p class="settings-hint as-public" { "Your name shows on the zap." }
            p class="settings-hint as-anon" { "Your name isn't shown, not even to them." }
        }
        // The button follows the amount as you type.
        div hidden h-get="/zap/button" h-trigger="input from:#zap-sats debounce:150ms" h-include="#zap-sats"
            h-target="#zap-go" h-swap="outer" h-sync="abort" h-push-url="false" {}
        (go(app, now, step))
        // The wallet's answer to the question the sheet asked it.
        div hidden h-get="/zap/balance" h-trigger="load delay:1500ms" h-include="#zap-sats"
            h-target="#zap-balance" h-swap="outer" h-push-url="false" {}
    }
}

/// The saved amounts, the one in the field marked. `oob` sends them beside
/// the button, to replace the page's.
fn pills(now: Option<u64>, oob: bool) -> Markup {
    html! {
        div id="zap-pills" class="pills" role="group" aria-label="Saved amounts" h-oob=[oob.then_some("outer")] {
            @for p in &settings::prefs().presets() {
                button type="submit" class="pill" formmethod="get" formnovalidate
                    name="pick" value=(p.sats) aria-label=(sats(p.sats))
                    aria-pressed=(if now == Some(p.sats) { "true" } else { "false" }) { (short(p.sats)) }
            }
        }
    }
}

/// The button, what's wrong if anything is, and the balance. The button
/// says its amount and sends it along (`shows`): when it isn't what's in
/// the field, the sheet comes back instead of paying. Without JavaScript
/// the button can't follow the field, so it says just "Zap".
fn go(app: &App, now: Option<u64>, step: Step) -> Markup {
    html! {
        div id="zap-go" class="zap-go" {
            p id="zap-problem" class="inline-error" role="alert" hidden[!matches!(step, Step::Problem(_))] {
                @if let Step::Problem(p) = step { (p) }
            }
            @if let Step::Note(n) = step { p class="settings-hint" role="status" { (n) } }
            @if let Step::Sure(n) = step {
                div class="zap-sure" role="group" aria-labelledby="zap-sure" {
                    p id="zap-sure" role="alert" {
                        strong { "Zap " (sats(n)) "?" }
                        " This is a large amount, double-check before sending."
                    }
                    div class="zap-buttons" {
                        button type="submit" formmethod="get" formnovalidate { "Cancel" }
                        button type="submit" class="primary" name="sure" value=(n) { "Send" }
                    }
                }
            } @else {
                @match now {
                    Some(n) => button type="submit" class="primary needs-js" name="shows" value=(n) { "Zap " (sats(n)) },
                    None => button type="submit" class="primary needs-js" disabled { "Zap" },
                }
                noscript { button type="submit" class="primary" { "Zap" } }
            }
            (balance_line(app, now))
        }
    }
}

/// The balance, which opens the wallet. Nothing when the wallet doesn't
/// share one.
fn balance_line(app: &App, now: Option<u64>) -> Markup {
    let Status::Ready(info) = app.core.wallet().status() else {
        return html! { span id="zap-balance" {} };
    };
    let Some(balance) = info.balance_msat.map(|m| m / 1000) else {
        return html! { span id="zap-balance" {} };
    };
    let short = now.is_some_and(|n| n > balance);
    html! {
        a id="zap-balance" class={ "zap-balance" @if short { " short" } } href="/wallet" {
            @if short { "Not enough. " }
            "Balance " (sats(balance))
            span class="visually-hidden" { ". Open the wallet" }
            span aria-hidden="true" { " ›" }
        }
    }
}

#[derive(Deserialize)]
pub struct AmountQuery {
    #[serde(default)]
    sats: String,
}

/// GET /zap/button: the button for the amount in the field.
pub async fn button(State(app): State<Shared>, Query(q): Query<AmountQuery>) -> Response {
    let now = amount(&q.sats);
    let step = match now {
        None if !q.sats.trim().is_empty() => Step::Problem(NOT_AN_AMOUNT),
        _ => Step::Ready,
    };
    shell::fragment(html! { (go(&app, now, step)) (pills(now, true)) })
}

/// GET /zap/balance: the balance line again, once the wallet has answered.
pub async fn balance(State(app): State<Shared>, Query(q): Query<AmountQuery>) -> Response {
    shell::fragment(balance_line(&app, amount(&q.sats)))
}

/// Their other ways to be paid. Each opens inside the sheet.
fn other(base: &str, ways: &Ways, typed: &Typed) -> Markup {
    html! {
        (typed.hidden())
        p class="settings-hint" {
            "Pay " (ways.name) " from another app. Satori can't see these payments, so they won't show up as a zap."
        }
        ul class="zap-others" aria-label="Other ways to pay" {
            @for (i, t) in ways.others.iter().enumerate() {
                li {
                    button type="submit" formaction=(base) formmethod="get" name="pay" value=(i) {
                        (crate::payto::mark(&t.target_type))
                        span class="pay-name" { (crate::payto::name_in_sheet(t)) }
                        @if let Some(ticker) = payto::ticker(&t.target_type) { span class="ticker" { (ticker) } }
                        @if let Some(net) = crate::payto::network_label(t) { span class="pay-net" { (net) } }
                        span class="ticker" aria-hidden="true" { "›" }
                    }
                }
            }
        }
    }
}

/// One payment target, opened: its QR code and address.
fn target_page(
    app: &App,
    target: &Target,
    ways: &Ways,
    typed: &Typed,
    t: &PaymentTarget,
) -> Response {
    let title = format!("Pay {} with {}", ways.name, crate::payto::name_in_sheet(t));
    let body = html! {
        div id="zap-sheet" class="zap-sheet zap-target" {
            (back_to(&target.sheet(), typed, "other", "Other ways to pay"))
            div class="pay-card" {
                (crate::payto::card_body(t, html! {}))
            }
            p class="settings-hint" { "No amount is attached, so your wallet asks for one." }
        }
    };
    show(app, target, &title, body)
}

/// A way back to the sheet that keeps what you typed.
fn back_to(base: &str, typed: &Typed, tab: &str, label: &str) -> Markup {
    html! {
        form class="zap-back" method="get" action=(base) {
            (typed.hidden())
            button type="submit" class="quiet" name="tab" value=(tab) { "‹ " (label) }
        }
    }
}

fn show(app: &App, target: &Target, title: &str, body: Markup) -> Response {
    shell::whole_page(
        shell::page_with_back(app, title, Nav::None, None, &target.home(), body),
        &target.sheet(),
    )
}

/// "2.1K" on a button with little room; its label says it in full.
fn short(n: u64) -> String {
    for (size, letter) in [(1_000_000, 'M'), (1_000, 'K')] {
        if n >= size && n.is_multiple_of(size / 10) {
            let tenths = n / (size / 10);
            return match tenths % 10 {
                0 => format!("{}{letter}", grouped(tenths / 10)),
                t => format!("{}.{t}{letter}", grouped(tenths / 10)),
            };
        }
    }
    grouped(n)
}

fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

// --- sending -----------------------------------------------------------------

#[derive(Deserialize, Default)]
pub struct ZapForm {
    /// "sheet" when it came from the zap sheet. Otherwise it's a tap on
    /// the bolt, which sends the instant amount.
    #[serde(default)]
    pub from: String,
    #[serde(flatten)]
    typed: Typed,
    /// The amount the button said, when it said one.
    #[serde(default)]
    shows: String,
    /// The large amount you said yes to.
    #[serde(default)]
    sure: String,
}

/// POST /p/{id}/zap: the sheet's Zap, for a person.
pub async fn zap_person(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(f): Form<ZapForm>,
) -> Response {
    match parse_person(&id) {
        Some(pk) => send(&app, headers, Target::Person(pk), f).await,
        None => profile::not_found(),
    }
}

/// What the sheet has to say before it can send.
#[derive(Debug, PartialEq)]
enum Check {
    Send(u64),
    Ask(u64),
    /// The button showed another amount.
    Changed,
    Problem(String),
}

fn check(f: &ZapForm) -> Check {
    let Some(n) = amount(&f.typed.sats) else {
        return Check::Problem(NOT_AN_AMOUNT.into());
    };
    if f.typed.message.trim().chars().count() > MESSAGE_CAP {
        return Check::Problem(format!("A message can be up to {MESSAGE_CAP} characters."));
    }
    if !f.shows.is_empty() && f.shows != n.to_string() {
        return Check::Changed;
    }
    if n > ASK_ABOVE && f.sure != n.to_string() {
        return Check::Ask(n);
    }
    Check::Send(n)
}

/// The sheet's Zap.
pub async fn send(app: &App, headers: HeaderMap, target: Target, f: ZapForm) -> Response {
    // Before anything else, or what comes back would have a new code.
    let code = app.zap_codes.lock().unwrap().look(&f.typed.once);
    let leave = |why: &str| {
        app.flash(Flash::Error(why.into()));
        shell::go(&headers, &target.home())
    };
    if code == Code::Used {
        return leave(STARTED);
    }
    let ways = Ways::of(app, &target, false).await;
    let again = |step: Step| sheet(app, &target, &ways, &f.typed, "lightning", step);
    if !app.core.wallet().is_ready() {
        // After a restart the wallet is still connecting, and the sheet
        // that follows by itself would lose the warning.
        if code == Code::Unknown {
            return leave(OUT_OF_DATE);
        }
        return again(Step::Problem("Your wallet isn't connected."));
    }
    let n = match check(&f) {
        Check::Send(n) => n,
        Check::Ask(n) => return again(Step::Sure(n)),
        Check::Changed => {
            return again(Step::Note("The amount changed. Check it, then press Zap."));
        }
        Check::Problem(p) => return again(Step::Problem(&p)),
    };
    let code = app.zap_codes.lock().unwrap().take(&f.typed.once);
    match code {
        Code::Fresh => {}
        Code::Used => return leave(STARTED),
        Code::Unknown => {
            return again(Step::Problem(OUT_OF_DATE));
        }
    }
    let privacy = if f.typed.anonymous() {
        ZapPrivacy::Anonymous
    } else {
        ZapPrivacy::Attributed
    };
    let message = f.typed.message.trim().to_string();
    let msat = n * 1000;
    let (rx, people) = match &target {
        Target::Post(ev) => (
            app.core.zap((**ev).clone(), msat, message, privacy),
            receivers(ev, msat),
        ),
        Target::Person(pk) => {
            let Some(lud) = ways.address.clone() else {
                return again(Step::Problem("They have no Lightning address."));
            };
            (app.core.zap_profile(*pk, lud, msat, message, privacy), 1)
        }
    };
    let typed = f.typed;
    let render: signer::Render = Box::new(move |app, outcome| {
        app.flash(match outcome {
            // Nothing was paid, so the sheet comes back as you left it.
            Outcome::Failed(why) => {
                let why = failed(&why);
                return sheet(
                    app,
                    &target,
                    &ways,
                    &typed,
                    "lightning",
                    Step::Problem(&why),
                );
            }
            Outcome::Unsure(why) => Flash::Error(why),
            Outcome::Slow => Flash::Error(SLOW.into()),
            _ if ways.split > 0 => Flash::Ok(format!("Zapped this post {}.", sats(n))),
            _ => Flash::Ok(format!("Zapped {} {}.", ways.name, sats(n))),
        });
        shell::go(&headers, &target.home())
    });
    signer::zap(app, rx, people, render).await
}

/// This sheet's zap began before. How it ended isn't known here.
const STARTED: &str = "That zap was already started, so it wasn't sent again. Check your wallet before you try again.";

const OUT_OF_DATE: &str = "This page was out of date, so nothing was sent now. If you pressed Zap before, check your wallet first.";

/// The page stopped waiting, but the zap didn't.
pub const SLOW: &str =
    "Your zap is taking a while and may still go through. Check your wallet before you try again.";

/// A zap that paid nothing, and why.
pub fn failed(why: &str) -> String {
    format!("The zap didn't go through. {}", sentence(why))
}

/// How many payments a zap on this post makes.
pub fn receivers(ev: &Event, msat: u64) -> usize {
    wallet::split_shares(msat, &wallet::zap_splits(ev))
        .len()
        .max(1)
}

// --- saved amounts -----------------------------------------------------------

pub const EDITOR_HINT: &str = "Amounts in sats, each with an optional message.";

/// The saved amounts and the one-tap switch, for the sheet and Settings.
/// `at` is where it sits, so a change comes back there.
pub fn editor(at: &str, typed: &Typed, step: Option<Result<&str, &str>>) -> Markup {
    let prefs = settings::prefs();
    let saved = prefs.presets();
    let full = saved.len() >= PRESET_CAP;
    let keep = html! {
        input type="hidden" name="at" value=(at);
        (typed.hidden())
    };
    html! {
        div class="zap-editor" {
            @match step {
                Some(Err(p)) => p class="inline-error" role="alert" { (p) },
                Some(Ok(n)) => p class="settings-hint" role="status" { (n) },
                None => {}
            }
            ul {
                @for p in &saved {
                    li {
                        span { (sats(p.sats)) @if !p.message.is_empty() { span class="muted" { " · " (p.message) } } }
                        form method="post" action="/zap/amounts" {
                            (keep)
                            button type="submit" class="quiet" name="remove" value=(p.sats)
                                aria-label={ "Remove " (sats(p.sats)) } { "Remove" }
                        }
                    }
                }
            }
            @if full {
                p class="settings-hint" { "That's all " (PRESET_CAP) ". Remove one to add another." }
            } @else {
                form class="zap-add" method="post" action="/zap/amounts" {
                    (keep)
                    label { span { "Amount" } input type="text" name="new_sats" inputmode="numeric" autocomplete="off" required maxlength="16"; }
                    label { span { "Message" } input type="text" name="new_message" maxlength=(MESSAGE_CAP) autocomplete="off" placeholder="Optional"; }
                    button type="submit" { "Add" }
                }
            }
            form class="zap-instant" method="post" action="/zap/instant" {
                (keep)
                input type="hidden" name="on" value=(if prefs.zap_instant { "0" } else { "1" });
                button type="submit" class="switch" role="switch" aria-checked=(if prefs.zap_instant { "true" } else { "false" }) {
                    span { "Zap with one tap" }
                }
                p class="settings-hint" {
                    @if prefs.zap_instant {
                        "The bolt sends " (sats(prefs.instant_sats())) " right away. Zap an amount, in a post's menu, opens the zap page."
                    } @else {
                        "The bolt opens the zap page."
                    }
                }
            }
        }
    }
}

fn editor_page(
    app: &App,
    target: &Target,
    typed: &Typed,
    step: Option<Result<&str, &str>>,
) -> Response {
    let body = html! {
        div id="zap-sheet" class="zap-sheet" {
            (back_to(&target.sheet(), typed, "lightning", "Done"))
            p class="settings-hint" { (EDITOR_HINT) }
            (editor(&target.home(), typed, step))
        }
    };
    show(app, target, "Saved amounts", body)
}

/// Where a change to the saved amounts came from.
const SETTINGS: &str = "settings";

/// The editor again, where it was.
async fn edited(app: &App, at: &str, typed: &Typed, step: Result<&str, &str>) -> Response {
    if at == SETTINGS {
        app.flash(match step {
            Ok(n) => Flash::Ok(n.into()),
            Err(p) => Flash::Error(p.into()),
        });
        return Redirect::to("/settings?tab=wallet").into_response();
    }
    match Target::find(app, at).await {
        Some(target) => editor_page(app, &target, typed, Some(step)),
        None => actions::gone(),
    }
}

#[derive(Deserialize, Default)]
pub struct AmountsForm {
    #[serde(default)]
    at: String,
    #[serde(flatten)]
    typed: Typed,
    #[serde(default)]
    new_sats: String,
    #[serde(default)]
    new_message: String,
    /// The saved amount to take away.
    #[serde(default)]
    remove: String,
}

/// POST /zap/amounts: save an amount, or take one away.
pub async fn amounts(State(app): State<Shared>, Form(f): Form<AmountsForm>) -> Response {
    let step = save_amounts(&f);
    edited(
        &app,
        &f.at,
        &f.typed,
        step.as_ref().map(|s| *s).map_err(String::as_str),
    )
    .await
}

fn save_amounts(f: &AmountsForm) -> Result<&'static str, String> {
    let mut list = settings::prefs().presets();
    let said = if let Ok(gone) = f.remove.parse::<u64>() {
        list.retain(|p| p.sats != gone);
        "Amount removed."
    } else {
        let sats = amount(&f.new_sats).ok_or(NOT_AN_AMOUNT)?;
        let message = f.new_message.trim().to_string();
        if message.chars().count() > MESSAGE_CAP {
            return Err(format!("A message can be up to {MESSAGE_CAP} characters."));
        }
        // The same amount again changes its message.
        if let Some(p) = list.iter_mut().find(|p| p.sats == sats) {
            p.message = message;
        } else if list.len() < PRESET_CAP {
            list.push(ZapPreset { sats, message });
        } else {
            return Err(format!(
                "You can save {PRESET_CAP} amounts. Remove one first."
            ));
        }
        "Amount saved."
    };
    settings::update_prefs(|p| p.zap_presets = list).map_err(|_| "Couldn't save that.")?;
    Ok(said)
}

#[derive(Deserialize, Default)]
pub struct InstantForm {
    #[serde(default)]
    at: String,
    #[serde(flatten)]
    typed: Typed,
    #[serde(default)]
    on: String,
}

/// POST /zap/instant: turn the one-tap zap on or off.
pub async fn instant(State(app): State<Shared>, Form(f): Form<InstantForm>) -> Response {
    let on = f.on == "1";
    let step = match settings::update_prefs(|p| p.zap_instant = on) {
        Ok(()) if on => Ok("Zap with one tap is on."),
        Ok(()) => Ok("Zap with one tap is off."),
        Err(_) => Err("Couldn't save that."),
    };
    edited(&app, &f.at, &f.typed, step).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ways(address: Option<&str>, others: usize) -> Ways {
        Ways {
            name: "Alice".into(),
            known: true,
            address: address.map(Into::into),
            split: 0,
            others: vec![
                PaymentTarget {
                    target_type: "monero".into(),
                    authority: "4abc".into(),
                };
                others
            ],
            looking: false,
        }
    }

    fn form(sats: &str, shows: &str, sure: &str) -> ZapForm {
        ZapForm {
            typed: Typed {
                sats: sats.into(),
                ..Default::default()
            },
            shows: shows.into(),
            sure: sure.into(),
            ..Default::default()
        }
    }

    #[test]
    fn an_amount_is_whole_sats_in_range() {
        assert_eq!(amount("21"), Some(21));
        assert_eq!(amount("2,100"), Some(2100));
        assert_eq!(amount(" 1 000 "), Some(1000));
        assert_eq!(amount("0"), None);
        assert_eq!(amount("1.5"), None);
        assert_eq!(amount("-5"), None);
        assert_eq!(amount("abc"), None);
        assert_eq!(amount("100000001"), None);
    }

    #[test]
    fn a_sheet_pays_once() {
        let mut codes = Codes::default();
        let a = codes.issue();
        assert_eq!(codes.take(&a), Code::Fresh);
        assert_eq!(codes.take(&a), Code::Used);
        assert_eq!(codes.take(""), Code::Unknown);
        assert_eq!(codes.take("made up"), Code::Unknown);
        // A question keeps the sheet's code; a sheet that paid gets a new one.
        let c = codes.issue();
        assert_eq!(codes.keep_or_issue(&c), c);
        assert_eq!(codes.take(&c), Code::Fresh);
        assert_eq!(codes.look(&c), Code::Used);
        assert_eq!(codes.look("made up"), Code::Unknown);
        assert_ne!(codes.keep_or_issue(&c), c);
        // The oldest are forgotten, never honoured twice.
        let b = codes.issue();
        for _ in 0..CODES {
            codes.issue();
        }
        assert_eq!(codes.take(&b), Code::Unknown);
        assert_eq!(codes.shown.len(), CODES);
    }

    #[test]
    fn only_the_amount_you_saw_is_sent() {
        assert_eq!(check(&form("2,100", "2100", "")), Check::Send(2100));
        // Without JavaScript the button shows none.
        assert_eq!(check(&form("2100", "", "")), Check::Send(2100));
        assert_eq!(check(&form("2100", "21", "")), Check::Changed);
        assert!(matches!(check(&form("x", "", "")), Check::Problem(_)));
    }

    #[test]
    fn a_large_amount_asks_first() {
        assert_eq!(check(&form("10000", "", "")), Check::Send(10_000));
        assert_eq!(check(&form("10001", "", "")), Check::Ask(10_001));
        assert_eq!(check(&form("10001", "", "10001")), Check::Send(10_001));
        // A yes to one amount isn't a yes to another.
        assert_eq!(check(&form("99999", "", "10001")), Check::Ask(99_999));
    }

    #[test]
    fn only_the_ways_they_take_have_a_tab() {
        let (l, o) = (Some(Tab::Lightning), Some(Tab::Other));
        assert_eq!(ways(Some("a@b.c"), 1).open(""), l);
        assert_eq!(ways(Some("a@b.c"), 1).open("other"), o);
        assert_eq!(ways(Some("a@b.c"), 0).open("other"), l);
        assert_eq!(ways(None, 2).open("lightning"), o);
        assert_eq!(ways(None, 0).open(""), None);
        // A split names its receivers, so the author needs no address.
        let split = Ways {
            split: 2,
            ..ways(None, 0)
        };
        assert_eq!(split.open(""), l);
    }

    #[test]
    fn a_saved_message_never_replaces_yours() {
        let saved = [
            ZapPreset {
                sats: 21,
                message: "Thanks".into(),
            },
            ZapPreset {
                sats: 100,
                message: "Great post".into(),
            },
            ZapPreset {
                sats: 500,
                message: String::new(),
            },
        ];
        let mut t = Typed::default();
        pick_saved(&mut t, 21, &saved);
        assert_eq!((t.sats.as_str(), t.message.as_str()), ("21", "Thanks"));
        pick_saved(&mut t, 100, &saved);
        assert_eq!(t.message, "Great post");
        pick_saved(&mut t, 500, &saved);
        assert_eq!(t.message, "");
        t.message = "My own words".into();
        pick_saved(&mut t, 21, &saved);
        assert_eq!(t.message, "My own words");
    }

    #[test]
    fn amounts_are_short_on_a_pill() {
        assert_eq!(short(21), "21");
        assert_eq!(short(2_100), "2.1K");
        assert_eq!(short(1_000), "1K");
        assert_eq!(short(1_234), "1,234");
        assert_eq!(short(1_000_000), "1M");
    }

    /// Fields sent twice over (a flattened struct reads them as text) still
    /// parse from a real form body.
    #[test]
    fn the_sheet_reads_back_what_it_sends() {
        let f: ZapForm = serde_urlencoded::from_str(
            "from=sheet&once=ab&sats=2100&message=Hi+there&anon=1&shows=2100",
        )
        .unwrap();
        assert_eq!((f.from.as_str(), f.typed.once.as_str()), ("sheet", "ab"));
        assert!(f.typed.anonymous());
        assert_eq!(f.typed.message, "Hi there");
        let bolt: ZapForm = serde_urlencoded::from_str("").unwrap();
        assert!(bolt.from.is_empty() && !bolt.typed.anonymous());
    }
}
