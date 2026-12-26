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
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::manager::{Core, FeedEvent, Profile};
use satori_core::nip::payto::{self, PaymentTarget};
use satori_core::scruple::wallet::pick_mint;
use satori_core::scruple::{Config, Problem, Target as ScrupleTarget};
use satori_core::wallet::{self, MESSAGE_CAP, Status, ZapPrivacy};
use serde::Deserialize;

use crate::form::Form;
use crate::pages::actions;
use crate::pages::post::note_id;
use crate::pages::profile::{self, parse_person};
use crate::pages::scruple;
use crate::pages::settings::{self, PRESET_CAP, Prefs, ZapPreset};
use crate::render::{self, counted, grouped, sats, sentence};
use crate::shell::{self, Icon, Nav, icon};
use crate::signer::{self, Outcome};
use crate::state::{App, Flash, Shared};

/// The most a zap can send, as desktop's field allows.
const MAX_SATS: u64 = 100_000_000;
/// Above this the sheet asks once more, as desktop and Android do.
const ASK_ABOVE: u64 = 10_000;
const ASK_ABOVE_GRAINS: u64 = 1_000_000;
/// What the Scruple tab starts with, as on desktop.
const FIRST_GRAINS: u64 = 10_000;
/// How long the sheet waits for what the relays know about someone new,
/// and how long the second look does, while the sheet is already showing.
const FIRST_LOOK: Duration = Duration::from_millis(800);
const SECOND_LOOK: Duration = Duration::from_secs(10);
/// How long an address waits for a newer one.
const NEWER_LOOK: Duration = Duration::from_secs(4);
const NOT_AN_AMOUNT: &str = "How many sats? A whole number, up to 100,000,000.";

/// A whole number above zero, however its thousands are written.
pub fn whole_number(text: &str) -> Option<u64> {
    let digits: String = text
        .chars()
        .filter(|c| !matches!(c, ',' | ' ' | '_'))
        .collect();
    digits.parse::<u64>().ok().filter(|n| *n > 0)
}

/// What a zap is counted in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    /// Lightning.
    Sats,
    /// Scruple eCash.
    Grains,
}

impl Unit {
    /// Read back what `key` wrote.
    fn of(key: &str) -> Unit {
        if key == "grains" {
            Unit::Grains
        } else {
            Unit::Sats
        }
    }

    fn key(self) -> &'static str {
        match self {
            Unit::Sats => "",
            Unit::Grains => "grains",
        }
    }

    fn tab(self) -> &'static str {
        match self {
            Unit::Sats => "lightning",
            Unit::Grains => "scruple",
        }
    }

    /// An amount typed into the sheet.
    fn amount(self, text: &str) -> Option<u64> {
        whole_number(text).filter(|n| self == Unit::Grains || *n <= MAX_SATS)
    }

    fn not_an_amount(self) -> &'static str {
        match self {
            Unit::Sats => NOT_AN_AMOUNT,
            Unit::Grains => "How many grains? A whole number.",
        }
    }

    fn words(self, n: u64) -> String {
        match self {
            Unit::Sats => sats(n),
            Unit::Grains => scruple::grains(n),
        }
    }

    fn ask_above(self) -> u64 {
        match self {
            Unit::Sats => ASK_ABOVE,
            Unit::Grains => ASK_ABOVE_GRAINS,
        }
    }

    fn saved(self, prefs: &Prefs) -> Vec<ZapPreset> {
        match self {
            Unit::Sats => prefs.presets(),
            Unit::Grains => prefs.grain_presets(),
        }
    }

    pub fn editor_hint(self) -> &'static str {
        match self {
            Unit::Sats => "Amounts in sats, each with an optional message.",
            Unit::Grains => "Amounts in grains, each with an optional message.",
        }
    }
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
pub enum Code {
    /// This sheet may send, now and never again.
    Fresh,
    Used,
    /// From before a restart, or very old. It may have been used.
    Unknown,
}

impl Code {
    /// Why a page with this code may not pay: `started` for one that did.
    pub fn refused(self, started: &'static str, old: &'static str) -> Option<&'static str> {
        match self {
            Code::Fresh => None,
            Code::Used => Some(started),
            // It may have paid before a restart.
            Code::Unknown => Some(old),
        }
    }
}

fn keep(list: &mut VecDeque<String>, code: String) {
    if list.len() == CODES {
        list.pop_front();
    }
    list.push_back(code);
}

impl Codes {
    pub fn issue(&mut self) -> String {
        let code = format!("{:032x}", rand::random::<u128>());
        keep(&mut self.shown, code.clone());
        code
    }

    /// The same code while a sheet asks or complains, so all its steps
    /// together pay once. A new one if it was used.
    pub fn keep_or_issue(&mut self, code: &str) -> String {
        if self.shown.iter().any(|c| c == code) {
            return code.to_string();
        }
        self.issue()
    }

    /// What a code is, without using it.
    pub fn look(&self, code: &str) -> Code {
        if self.used.iter().any(|c| c == code) {
            Code::Used
        } else if self.shown.iter().any(|c| c == code) {
            Code::Fresh
        } else {
            Code::Unknown
        }
    }

    /// Its payment ended without paying anything, for certain, so the page
    /// may try again, however you got back to it.
    pub fn release(&mut self, code: &str) {
        if let Some(i) = self.used.iter().position(|c| c == code) {
            self.used.remove(i);
            keep(&mut self.shown, code.to_string());
        }
    }

    /// What a sheet that comes back says first, or its new code would let
    /// it pay a second time without a word. A new sheet has no code yet.
    fn reopened(&self, code: &str) -> Option<&'static str> {
        if code.is_empty() {
            return None;
        }
        self.look(code).refused(STARTED, OUT_OF_DATE)
    }

    pub fn take(&mut self, code: &str) -> Code {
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
    /// How they take zaps in Scruple, if they do and this post can.
    scruple: Option<Config>,
    /// Too few relays answered to say whether they take Scruple.
    scruple_unsure: bool,
    /// A post that only takes zaps over Lightning, whoever wrote it.
    only_lightning: bool,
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
    Scruple,
    Other,
}

impl Tab {
    fn named(key: &str) -> Tab {
        match key {
            "other" => Tab::Other,
            "scruple" => Tab::Scruple,
            _ => Tab::Lightning,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Tab::Lightning => "lightning",
            Tab::Scruple => "scruple",
            Tab::Other => "other",
        }
    }
}

impl Ways {
    /// `late` gives the relays longer, for a page that's already showing.
    /// Scruple takes the longest to find out, so once there's another way
    /// to pay, only `scruple` waits for it.
    /// `again` asks the relays about Scruple even if they just gave no
    /// answer.
    async fn of(app: &App, target: &Target, late: bool, scruple: bool, again: bool) -> Ways {
        let who = target.who();
        let wait = if late { SECOND_LOOK } else { FIRST_LOOK };
        let start = Instant::now();
        let takes_scruple = match target {
            Target::Post(ev) => Core::takes_scruple_zaps(ev),
            Target::Person(_) => true,
        };
        // It looks on its own while the others do.
        let silent = !again && scruple::no_answer_lately(app, &who);
        let config = (takes_scruple && !silent).then(|| app.core.scruple_config(who));
        let (found, targets) = tokio::join!(
            tokio::time::timeout(wait, profile_of(app, who)),
            tokio::time::timeout(wait, app.core.payment_targets(who)),
        );
        let found = found.ok().flatten();
        let address = found
            .as_ref()
            .map(|p| p.lud.trim().to_string())
            .filter(|l| !l.is_empty());
        let mut looking = found.is_none() || targets.is_err();
        let others: Vec<PaymentTarget> = targets
            .unwrap_or_default()
            .into_iter()
            .take(payto::MAX_TARGETS)
            .filter(|t| !payto::duplicates_zap_address(t, address.as_deref()))
            .collect();
        let split = match target {
            Target::Post(ev) if wallet::zap_splits(ev).is_empty() => 0,
            // An amount large enough that nobody's share rounds to nothing.
            Target::Post(ev) => receivers(ev, MAX_SATS * 1000),
            Target::Person(_) => 0,
        };
        let has_another = address.is_some() || split > 0 || !others.is_empty();
        let wait = if scruple || !has_another {
            wait
        } else {
            FIRST_LOOK
        };
        let mut scruple_unsure = takes_scruple && silent;
        looking |= scruple_unsure;
        let config = match config {
            None => None,
            Some(look) => {
                let left = wait.saturating_sub(start.elapsed());
                match tokio::time::timeout(left, look).await {
                    Ok(Ok(Ok(config))) => config,
                    asked => {
                        // Out of time after the short wait says little.
                        if asked.is_ok() || late {
                            scruple::note_no_answer(app, who);
                        }
                        looking = true;
                        scruple_unsure = true;
                        None
                    }
                }
            }
        };
        Ways {
            name: match &found {
                Some(p) if !p.name.is_empty() => p.name.clone(),
                _ => render::short_key(&who),
            },
            known: found.is_some(),
            address,
            split,
            scruple: config,
            scruple_unsure,
            only_lightning: !takes_scruple,
            others,
            looking,
        }
    }

    fn lightning(&self) -> bool {
        self.address.is_some() || self.split > 0
    }

    /// The tabs for the ways they take.
    fn tabs(&self) -> Vec<Tab> {
        [
            (self.lightning(), Tab::Lightning),
            (self.scruple.is_some(), Tab::Scruple),
            (!self.others.is_empty(), Tab::Other),
        ]
        .into_iter()
        .filter_map(|(on, tab)| on.then_some(tab))
        .collect()
    }

    /// Whether to hold the page back until the relays say how they take
    /// Scruple: it was asked for, or it's the only wallet you have.
    fn worth_waiting(&self, asked: &str, have: Have) -> bool {
        self.looking && self.scruple.is_none() && wants_scruple(asked, have)
    }

    /// The tab to show: the one asked for if they take it, else the first
    /// you have a wallet for, else the first.
    fn open(&self, asked: &str, have: Have) -> Option<Tab> {
        let tabs = self.tabs();
        let ready = |t: &&Tab| match t {
            Tab::Lightning => have.lightning,
            Tab::Scruple => have.scruple,
            Tab::Other => false,
        };
        tabs.iter()
            .find(|t| t.key() == asked)
            .or_else(|| tabs.iter().find(ready))
            .or(tabs.first())
            .copied()
    }
}

fn wants_scruple(asked: &str, have: Have) -> bool {
    match asked {
        "" => have.scruple && !have.lightning,
        asked => Tab::named(asked) == Tab::Scruple,
    }
}

/// The wallets you have.
#[derive(Clone, Copy, Default)]
struct Have {
    lightning: bool,
    scruple: bool,
}

impl Have {
    fn of(app: &App) -> Have {
        Have {
            lightning: !matches!(app.core.wallet().status(), Status::Disconnected),
            scruple: app.core.scruple().with_state(|s| s.exists),
        }
    }
}

// --- the sheet ---------------------------------------------------------------

/// What you typed, carried through every step of the sheet.
#[derive(Deserialize, Default, Clone)]
pub struct Typed {
    #[serde(default)]
    sats: String,
    /// The Scruple tab's amount. Each tab keeps its own.
    #[serde(default)]
    grains: String,
    /// The unit of the tab it came from: [`Unit::key`].
    #[serde(default)]
    unit: String,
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

    /// Nothing typed, for editing the saved amounts of `unit`.
    pub fn saved_in(unit: Unit) -> Typed {
        Typed {
            unit: unit.key().into(),
            ..Default::default()
        }
    }

    fn unit(&self) -> Unit {
        Unit::of(&self.unit)
    }

    /// The amount in the tab's own unit, as typed.
    fn text(&self, unit: Unit) -> &str {
        match unit {
            Unit::Sats => &self.sats,
            Unit::Grains => &self.grains,
        }
    }

    fn hidden(&self) -> Markup {
        html! {
            input type="hidden" name="sats" value=(self.sats);
            input type="hidden" name="grains" value=(self.grains);
            input type="hidden" name="unit" value=(self.unit);
            input type="hidden" name="message" value=(self.message);
            input type="hidden" name="anon" value=(self.anon);
            input type="hidden" name="once" value=(self.once);
        }
    }
}

#[derive(Deserialize, Default)]
pub struct SheetQuery {
    #[serde(default)]
    sats: Option<String>,
    #[serde(default)]
    grains: Option<String>,
    #[serde(default)]
    unit: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    anon: String,
    /// The code of the sheet it came from.
    #[serde(default)]
    once: String,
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
    headers: HeaderMap,
    Query(q): Query<SheetQuery>,
) -> Response {
    match actions::find(&app, &id).await {
        Some(ev) => page(&app, &headers, Target::Post(Box::new(ev)), q).await,
        None => actions::gone(),
    }
}

/// GET /p/{id}/zap: the sheet, for a person.
pub async fn person_page(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(q): Query<SheetQuery>,
) -> Response {
    match parse_person(&id) {
        Some(pk) => page(&app, &headers, Target::Person(pk), q).await,
        None => profile::not_found(),
    }
}

async fn page(app: &Shared, headers: &HeaderMap, target: Target, mut q: SheetQuery) -> Response {
    // Freshly opened: ask the wallet for its balance, without waiting. Not
    // the mint: the zap would have to wait until it answered.
    if q.sats.is_none() {
        app.core.refresh_wallet_balance();
        // Only the Scruple tab waits for that wallet to open.
        let open = {
            let app = app.clone();
            tokio::spawn(async move { scruple::opened(&app).await })
        };
        if wants_scruple(&q.tab, Have::of(app)) {
            let _ = open.await;
        }
    }
    let prefs = settings::prefs();
    let mut typed = Typed {
        sats: q.sats.unwrap_or_else(|| prefs.instant_sats().to_string()),
        grains: q.grains.unwrap_or_else(|| FIRST_GRAINS.to_string()),
        unit: q.unit,
        message: q.message,
        anon: q.anon,
        once: q.once,
    };
    if let Some(pick) = q.pick {
        let saved = typed.unit().saved(&prefs);
        pick_saved(&mut typed, pick, &saved);
    }
    // These fields arrive in an address, which Form's check doesn't read.
    let secret = [&typed.sats, &typed.grains, &typed.message]
        .into_iter()
        .any(|t| satori_core::tripwire::has_private_key(t));
    if secret {
        typed.sats = prefs.instant_sats().to_string();
        typed.grains = FIRST_GRAINS.to_string();
        typed.message.clear();
    }
    let started = app.zap_codes.lock().unwrap().reopened(&typed.once);
    let wrong = secret.then_some(KEY_TAKEN_OUT).or(started);
    if q.edit.is_some() {
        // The sheet says it, once you're done here.
        return editor_page(app, &target, &typed, secret.then_some(Err(KEY_TAKEN_OUT)));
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
    // A saved amount or a pencil stays in the tab it's in.
    let tab = match q.tab.as_str() {
        "" if typed.unit() == Unit::Grains => Unit::Grains.tab(),
        tab => tab,
    };
    let for_scruple = wants_scruple(tab, Have::of(app)) || q.late.as_deref() == Some("all");
    let late = q.late.is_some();
    let ways = Ways::of(app, &target, late, for_scruple, late).await;
    if let (Some(t), false) = (q.pay.and_then(|i| ways.others.get(i)), secret) {
        return target_page(app, &target, &ways, &typed, t);
    }
    let step = wrong.map_or(Step::Ready, Step::Problem);
    // Asked with more time and still no answer: say so, don't ask again.
    let gave_up = q.late.is_some() && ways.looking && (for_scruple || ways.tabs().is_empty());
    let ways = Ways {
        looking: ways.looking && !gave_up,
        known: ways.known && !gave_up,
        ..ways
    };
    // Waiting for the wallet gets just the sheet, or it would take a
    // message meant for another page.
    let by_itself = shell::is_fragment_request(headers);
    if by_itself && !late {
        return shell::fragment(sheet_body(app, &target, &ways, &typed, tab, step).1);
    }
    let mut res = sheet(app, &target, &ways, &typed, tab, step);
    if by_itself {
        // The whole page, since the title may have changed too, but not
        // another entry in the browser's history.
        res.headers_mut().remove("H-Push-Url");
    }
    res
}

const KEY_TAKEN_OUT: &str = "That looked like a private key (nsec…), so it was taken out. It was in this page's address, so clear it from your browser's history too. Never share it with anyone.";

/// A saved amount fills the field. Its message fills an empty one, or
/// replaces another saved amount's, but never what you wrote.
fn pick_saved(typed: &mut Typed, pick: u64, saved: &[ZapPreset]) {
    match typed.unit() {
        Unit::Sats => typed.sats = pick.to_string(),
        Unit::Grains => typed.grains = pick.to_string(),
    }
    let from_saved = saved
        .iter()
        .any(|p| !p.message.is_empty() && p.message == typed.message);
    if typed.message.trim().is_empty() || from_saved {
        typed.message = saved
            .iter()
            .find(|p| p.amount == pick)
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
    let (title, body) = sheet_body(app, target, ways, typed, tab, step);
    show(app, target, &title, body)
}

/// The sheet's title, and the sheet.
fn sheet_body(
    app: &App,
    target: &Target,
    ways: &Ways,
    typed: &Typed,
    tab: &str,
    step: Step,
) -> (String, Markup) {
    let base = target.sheet();
    let have = Have::of(app);
    let asked = (!tab.is_empty()).then(|| Tab::named(tab).key());
    let tab = if ways.worth_waiting(tab, have) {
        None
    } else {
        ways.open(tab, have)
    };
    let name = &ways.name;
    let title = match tab {
        Some(Tab::Other) => format!("Pay {name}"),
        // Its zaps may not go to the author at all.
        _ if ways.split > 0 => "Zap this post".into(),
        _ => format!("Zap {name}"),
    };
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
                Some(Tab::Scruple) | None => {}
            }
            @if let Some(open) = tab {
                form id="zap-form" method="post" action=(base) {
                    @if open != Tab::Other {
                        // The default button, so Enter in a field zaps
                        // rather than changing the tab.
                        button type="submit" class="visually-hidden" tabindex="-1" aria-hidden="true" { "Zap" }
                    }
                    // Not while the wallet is opening: that asks again soon.
                    (tabs(&base, open, &ways.tabs(), ways.looking && !settling(app, open)))
                    @match open {
                        Tab::Lightning => (lightning(app, target, ways, typed, step)),
                        Tab::Scruple => (in_scruple(app, target, ways, typed, step)),
                        Tab::Other => (other(&base, ways, typed)),
                    }
                }
            } @else if ways.looking {
                // Keeps what you typed.
                form id="zap-late" method="get" action=(base) {
                    (typed.hidden())
                    input type="hidden" name="late" value="1";
                    @if let Some(asked) = asked { input type="hidden" name="tab" value=(asked); }
                    div class="zap-none" role="status" h-get=(base) h-trigger="load" h-include="#zap-late"
                        h-select="#zap-sheet" h-target="#zap-sheet" h-swap="inner" h-push-url="false" {
                        "Looking for ways to pay…"
                        noscript { p { button type="submit" { "Look again" } } }
                    }
                }
            } @else {
                p class="zap-none" role="status" {
                    @if ways.known && ways.only_lightning {
                        "This post only takes zaps over Lightning, and " (name) " has no Lightning address."
                    } @else if ways.known { (name) " hasn't set up a way to be zapped yet." }
                    @else {
                        "Couldn't find out how to zap " (name) ", because too few relays answered. "
                    }
                }
                @if let Step::Problem(p) = step { p class="inline-error centered" role="alert" { (p) } }
                @if !ways.known {
                    form class="zap-none" method="get" action=(base) {
                        (typed.hidden())
                        button type="submit" name="late" value="1" { "Try again" }
                    }
                }
            }
        }
    };
    (title, body)
}

/// Whether the sheet is waiting for this tab's wallet, and looks again by
/// itself.
fn settling(app: &App, tab: Tab) -> bool {
    match tab {
        Tab::Lightning => matches!(app.core.wallet().status(), Status::Connecting),
        Tab::Scruple => app
            .core
            .scruple()
            .with_state(|s| s.exists && !s.is_open() && s.problem.is_none()),
        Tab::Other => false,
    }
}

/// The tabs, when there are more than one. They're buttons of the form, so they keep
/// what you typed. While the relays are still looking for other ways to
/// pay, the tabs follow by themselves.
fn tabs(base: &str, open: Tab, all: &[Tab], looking: bool) -> Markup {
    let tab = |tab: Tab| {
        let label = match tab {
            Tab::Lightning => html! { (icon(Icon::Zap)) "Lightning" },
            Tab::Scruple => html! { (crate::payto::mark("scruple")) "Scruple" },
            Tab::Other => html! { "Other" },
        };
        html! {
            button type="submit" formaction=(base) formmethod="get" formnovalidate name="tab" value=(tab.key())
                aria-current=[(tab == open).then_some("true")] { (label) }
        }
    };
    html! {
        div id="zap-tabs" h-get=[looking.then(|| format!("{base}/tabs?tab={}", open.key()))] h-trigger=[looking.then_some("load")]
            h-target=[looking.then_some("#zap-tabs")] h-swap=[looking.then_some("outer")] h-push-url=[looking.then_some("false")] {
            @if all.len() > 1 {
                div class="segments" role="group" aria-label="Ways to pay" {
                    @for t in all { (tab(*t)) }
                }
            } @else if looking {
                noscript {
                    button type="submit" class="quiet" formaction=(base) formmethod="get" formnovalidate name="late" value="all" {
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
    let ways = Ways::of(app, &target, true, true, true).await;
    let open = Tab::named(&q.tab);
    shell::fragment(tabs(&target.sheet(), open, &ways.tabs(), false))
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

/// Someone with only a Scruple wallet needs to know why it can't be used.
fn why_not_scruple(ways: &Ways, base: &str) -> Markup {
    html! {
        @if ways.split > 0 {
            p { "This post splits its zaps between several people, which only works over Lightning. Connect a Lightning wallet to zap it." }
        } @else if ways.only_lightning {
            p { "This post only takes zaps over Lightning. Connect a Lightning wallet to zap it." }
        } @else if ways.scruple_unsure {
            p {
                "Couldn't check whether " (ways.name) " takes zaps in Scruple, because too few relays answered. "
                button type="submit" class="quiet" formaction=(base) formmethod="get" formnovalidate name="late" value="1" { "Try again" }
            }
        } @else {
            p { (ways.name) " doesn't take zaps in Scruple, so your Scruple wallet can't be used here. Connect a Lightning wallet to zap them." }
        }
    }
}

fn lightning(app: &App, target: &Target, ways: &Ways, typed: &Typed, step: Step) -> Markup {
    let base = target.sheet();
    match app.core.wallet().status() {
        Status::Ready(_) => fields(app, target, None, typed, Unit::Sats, step),
        Status::Connecting => html! {
            (typed.hidden())
            div class="zap-setup" role="status"
                h-get={ (base) "?tab=lightning" } h-trigger="every 2s visible" h-sync="drop" h-include="#zap-form" h-select="#zap-sheet"
                h-target="#zap-sheet" h-swap="inner" h-push-url="false" {
                p { "Reaching your wallet…" }
                noscript { button type="submit" formaction=(base) formmethod="get" name="tab" value="lightning" { "Check again" } }
            }
        },
        Status::Disconnected => html! {
            (typed.hidden())
            div class="zap-setup" {
                (icon(Icon::Zap))
                h2 { "Wallet not connected" }
                @if let Step::Problem(p) = step { p class="inline-error" role="alert" { (p) } }
                @if ways.scruple.is_none() && Have::of(app).scruple {
                    (why_not_scruple(ways, &base))
                } @else {
                    p { "Connect a Lightning wallet to send zaps." }
                }
                a class="button primary" href="/wallet?tab=lightning" { "Connect a wallet" }
            }
        },
    }
}

fn in_scruple(app: &App, target: &Target, ways: &Ways, typed: &Typed, step: Step) -> Markup {
    let state = app.core.scruple().state();
    let base = target.sheet();
    if !state.exists {
        return html! {
            (typed.hidden())
            div class="zap-setup" {
                (crate::payto::mark("scruple"))
                h2 { "You need a Scruple wallet" }
                @if let Step::Problem(p) = step { p class="inline-error" role="alert" { (p) } }
                p { (ways.name) " takes zaps in Scruple. Create a wallet in Satori, or import the 24 words of one you have." }
                a class="button primary" href=(scruple::HOME) { "Set up Scruple" }
            }
        };
    }
    if let (false, Some(p)) = (state.is_open(), state.problem) {
        return html! {
            (typed.hidden())
            div class="zap-setup" {
                (crate::payto::mark("scruple"))
                h2 { "Your Scruple wallet isn't open" }
                p class="inline-error" role="alert" { (scruple::problem(p)) }
                a class="button primary" href=(scruple::HOME) { "Open the wallet" }
            }
        };
    }
    if !state.is_open() {
        return html! {
            (typed.hidden())
            div class="zap-setup" role="status"
                h-get={ (base) "?tab=scruple" } h-trigger="every 2s visible" h-sync="drop" h-include="#zap-form" h-select="#zap-sheet"
                h-target="#zap-sheet" h-swap="inner" h-push-url="false" {
                p { "Opening your wallet…" }
                noscript { button type="submit" formaction=(base) formmethod="get" name="tab" value="scruple" { "Check again" } }
            }
        };
    }
    fields(
        app,
        target,
        ways.scruple.as_ref(),
        typed,
        Unit::Grains,
        step,
    )
}

/// `config`: how they take zaps in Scruple, on that tab.
fn fields(
    app: &App,
    target: &Target,
    config: Option<&Config>,
    typed: &Typed,
    unit: Unit,
    step: Step,
) -> Markup {
    let base = &target.sheet();
    let now = unit.amount(typed.text(unit));
    let field = match unit {
        Unit::Sats => "zap-sats",
        Unit::Grains => "zap-grains",
    };
    // The amount's name in the form, so each tab's stays its own.
    let (name, other, others) = match unit {
        Unit::Sats => ("sats", "grains", &typed.grains),
        Unit::Grains => ("grains", "sats", &typed.sats),
    };
    let button = match unit {
        Unit::Sats => "/zap/button".to_string(),
        Unit::Grains => format!("/zap/button?who={}", render::npub(&target.who())),
    };
    let (public, anonymous) = match unit {
        Unit::Sats => (
            "Your name shows on the zap.",
            "Your name isn't shown, not even to them.",
        ),
        Unit::Grains => (
            "Your name, message and amount are public.",
            "Your name isn't shown. The message and amount are public.",
        ),
    };
    html! {
        input type="hidden" name="from" value="sheet";
        input type="hidden" name="unit" value=(unit.key());
        input type="hidden" name=(other) value=(others);
        input type="hidden" name="once" value=(app.zap_codes.lock().unwrap().keep_or_issue(&typed.once));
        div class="zap-hero" {
            label for=(field) class="visually-hidden" { "Amount, in " (name) }
            input id=(field) type="text" name=(name) inputmode="numeric" autocomplete="off" required
                maxlength="16" value=(typed.text(unit)) autofocus aria-describedby="zap-problem";
            (unit_line(unit, now, false))
        }
        div class="zap-saved" {
            (pills(unit, now, false))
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
            p class="settings-hint as-public" { (public) }
            p class="settings-hint as-anon" { (anonymous) }
        }
        // The button follows the amount as you type.
        div hidden h-get=(button) h-trigger={ "input from:#" (field) " debounce:150ms" } h-include={ "#" (field) }
            h-target="#zap-go" h-swap="outer" h-sync="abort" h-push-url="false" {}
        (go(app, unit, config, now, step))
        // The wallet's answer to the question the sheet asked it.
        @if unit == Unit::Sats {
            div hidden h-get="/zap/balance" h-trigger="load delay:1500ms" h-include="#zap-sats"
                h-target="#zap-balance" h-swap="outer" h-push-url="false" {}
        }
    }
}

/// The unit under the amount, and for grains what that is in XSL. `oob` as
/// in [`pills`].
fn unit_line(unit: Unit, now: Option<u64>, oob: bool) -> Markup {
    html! {
        span id="zap-unit" aria-hidden="true" h-oob=[oob.then_some("outer")] {
            @match unit {
                Unit::Sats => "sats",
                Unit::Grains => (scruple::unit(now.unwrap_or(0))),
            }
        }
    }
}

/// The saved amounts, the one in the field marked. `oob` sends them beside
/// the button, to replace the page's.
fn pills(unit: Unit, now: Option<u64>, oob: bool) -> Markup {
    html! {
        div id="zap-pills" class="pills" role="group" aria-label="Saved amounts" h-oob=[oob.then_some("outer")] {
            @for p in &unit.saved(&settings::prefs()) {
                button type="submit" class="pill" formmethod="get" formnovalidate
                    name="pick" value=(p.amount) aria-label=(unit.words(p.amount))
                    aria-pressed=(if now == Some(p.amount) { "true" } else { "false" }) { (short(p.amount)) }
            }
        }
    }
}

/// The button, what's wrong if anything is, and the balance. The button
/// says its amount and sends it along (`shows`): when it isn't what's in
/// the field, the sheet comes back instead of paying. Without JavaScript
/// the button can't follow the field, so it says just "Zap".
fn go(app: &App, unit: Unit, config: Option<&Config>, now: Option<u64>, step: Step) -> Markup {
    let refused = now.zip(config).and_then(|(n, c)| {
        app.core
            .scruple()
            .with_state(|s| pick_mint(&s.mints, c, n).err())
    });
    // The balance line says it when there isn't enough, or no mint at all.
    let said = refused
        .filter(|p| *p != Problem::Balance)
        .map(scruple::problem);
    let no_mints = unit == Unit::Grains && app.core.scruple().with_state(|s| s.mints.is_empty());
    let step = match (step, said) {
        (Step::Ready, Some(why)) if !no_mints => Step::Problem(why),
        (step, _) => step,
    };
    html! {
        div id="zap-go" class="zap-go" {
            p id="zap-problem" class="inline-error" role="alert" hidden[!matches!(step, Step::Problem(_))] {
                @if let Step::Problem(p) = step { (p) }
            }
            @if let Step::Note(n) = step { p class="settings-hint" role="status" { (n) } }
            @if let Step::Sure(n) = step {
                div class="zap-sure" role="group" aria-labelledby="zap-sure" {
                    p id="zap-sure" role="alert" {
                        strong { "Zap " (unit.words(n)) "?" }
                        " This is a large amount, double-check before sending."
                    }
                    div class="zap-buttons" {
                        button type="submit" formmethod="get" formnovalidate { "Cancel" }
                        button type="submit" class="primary" name="sure" value=(n) { "Send" }
                    }
                }
            } @else {
                @match now {
                    Some(n) => button type="submit" class="primary needs-js" name="shows" value=(n)
                        disabled[refused.is_some()] { "Zap " (unit.words(n)) },
                    None => button type="submit" class="primary needs-js" disabled { "Zap" },
                }
                noscript { button type="submit" class="primary" { "Zap" } }
            }
            @match unit {
                Unit::Sats => (balance_line(app, now)),
                Unit::Grains => (scruple_line(app, config, now, refused)),
            }
        }
    }
}

/// The Scruple balance and the mint's fee, which open the wallet.
fn scruple_line(
    app: &App,
    config: Option<&Config>,
    now: Option<u64>,
    refused: Option<Problem>,
) -> Markup {
    let state = app.core.scruple().state();
    let wrong = state
        .problem
        .or(state.mints.is_empty().then_some(Problem::Unreachable));
    let short = refused == Some(Problem::Balance);
    let mint = config.and_then(|c| pick_mint(&state.mints, c, now.unwrap_or(1)).ok());
    let fee = mint.as_ref().or(state.mints.first()).map_or(0, |m| m.fee);
    html! {
        a id="zap-balance" class={ "zap-balance" @if short || wrong.is_some() { " short" } } href=(scruple::HOME) {
            @if let Some(p) = wrong { (scruple::problem(p)) }
            @else {
                @if short { "Not enough. " }
                "Balance " (scruple::grains(state.balance)) " · Mint fee " (scruple::grains(fee))
            }
            span class="visually-hidden" { ". Open the wallet" }
            span aria-hidden="true" { " ›" }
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
        a id="zap-balance" class={ "zap-balance" @if short { " short" } } href="/wallet?tab=lightning" {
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
    #[serde(default)]
    grains: String,
    /// Who a zap in Scruple is for.
    #[serde(default)]
    who: Option<String>,
}

/// GET /zap/button: the button for the amount in the field.
pub async fn button(State(app): State<Shared>, Query(q): Query<AmountQuery>) -> Response {
    let who = q.who.as_deref().and_then(parse_person);
    let (unit, text) = match who {
        Some(_) => (Unit::Grains, &q.grains),
        None => (Unit::Sats, &q.sats),
    };
    // The sheet looked this up, so it's remembered.
    let config = match who {
        Some(pk) => tokio::time::timeout(FIRST_LOOK, app.core.scruple_config(pk))
            .await
            .ok()
            .and_then(|c| c.ok()?.ok()?),
        None => None,
    };
    let now = unit.amount(text);
    let step = match now {
        None if !text.trim().is_empty() => Step::Problem(unit.not_an_amount()),
        _ => Step::Ready,
    };
    shell::fragment(html! {
        (go(&app, unit, config.as_ref(), now, step))
        (pills(unit, now, true))
        (unit_line(unit, now, true))
    })
}

/// GET /zap/balance: the balance line again, once the wallet has answered.
pub async fn balance(State(app): State<Shared>, Query(q): Query<AmountQuery>) -> Response {
    shell::fragment(balance_line(&app, Unit::Sats.amount(&q.sats)))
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
    let unit = f.typed.unit();
    let Some(n) = unit.amount(f.typed.text(unit)) else {
        return Check::Problem(unit.not_an_amount().into());
    };
    if f.typed.message.trim().chars().count() > MESSAGE_CAP {
        return Check::Problem(format!("A message can be up to {MESSAGE_CAP} characters."));
    }
    if !f.shows.is_empty() && f.shows != n.to_string() {
        return Check::Changed;
    }
    if n > unit.ask_above() && f.sure != n.to_string() {
        return Check::Ask(n);
    }
    Check::Send(n)
}

/// The sheet's Zap.
pub async fn send(app: &Shared, headers: HeaderMap, target: Target, f: ZapForm) -> Response {
    // Before anything else, or what comes back would have a new code.
    let code = app.zap_codes.lock().unwrap().look(&f.typed.once);
    let leave = |why: &str| {
        app.flash(Flash::Error(why.into()));
        shell::go(&headers, &target.home())
    };
    if let Some(why) = code.refused(STARTED, OUT_OF_DATE) {
        return leave(why);
    }
    let unit = f.typed.unit();
    let in_grains = unit == Unit::Grains;
    let ways = Ways::of(app, &target, in_grains, in_grains, in_grains).await;
    let again = |step: Step| sheet(app, &target, &ways, &f.typed, unit.tab(), step);
    if unit == Unit::Grains {
        let ready = app.core.scruple().with_state(|s| s.can_zap());
        if !ready {
            return again(Step::Problem("Your Scruple wallet isn't ready."));
        }
        if ways.scruple.is_none() {
            let why = if ways.looking {
                scruple::problem(Problem::NoAnswer)
            } else {
                "They don't take zaps in Scruple."
            };
            return leave(why);
        }
    } else if !app.core.wallet().is_ready() {
        return again(Step::Problem("Your wallet isn't connected."));
    } else if !ways.lightning() {
        return leave("They have no Lightning address.");
    }
    let n = match check(&f) {
        Check::Send(n) => n,
        Check::Ask(n) => return again(Step::Sure(n)),
        Check::Changed => {
            return again(Step::Note("The amount changed. Check it, then press Zap."));
        }
        Check::Problem(p) => return again(Step::Problem(&p)),
    };
    if let Some(c) = ways.scruple.as_ref().filter(|_| unit == Unit::Grains) {
        let refused = app
            .core
            .scruple()
            .with_state(|s| pick_mint(&s.mints, c, n).err());
        if let Some(p) = refused {
            return again(Step::Problem(scruple::problem(p)));
        }
    }
    let busy = match unit {
        Unit::Sats => None,
        Unit::Grains => match scruple::Zapping::start(app) {
            Some(busy) => Some(busy),
            None => return leave(scruple::BUSY),
        },
    };
    let code = app.zap_codes.lock().unwrap().take(&f.typed.once);
    if let Some(why) = code.refused(STARTED, OUT_OF_DATE) {
        return leave(why);
    }
    let privacy = if f.typed.anonymous() {
        ZapPrivacy::Anonymous
    } else {
        ZapPrivacy::Attributed
    };
    let message = f.typed.message.trim().to_string();
    if let Some(busy) = busy {
        return send_scruple(
            app, busy, headers, target, ways, f.typed, n, message, privacy,
        )
        .await;
    }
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
                app.zap_codes.lock().unwrap().release(&typed.once);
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

/// A zap in Scruple. The core pays and delivers it, and carries on if this
/// page stops waiting.
#[allow(clippy::too_many_arguments)]
async fn send_scruple(
    app: &Shared,
    busy: scruple::Zapping,
    headers: HeaderMap,
    target: Target,
    ways: Ways,
    typed: Typed,
    grains: u64,
    message: String,
    privacy: ZapPrivacy,
) -> Response {
    let to = match &target {
        Target::Post(ev) => ScrupleTarget::note(ev),
        Target::Person(pk) => ScrupleTarget::person(pk),
    };
    let zap = busy.until(app.core.zap_scruple(to, grains, message, privacy));
    let shared = app.clone();
    let late = headers.clone();
    let home = target.home();
    let work = async move {
        match zap.await.unwrap_or(Err(Problem::Unfinished)) {
            Ok(()) => {
                let said = format!("Zapped {} {}.", ways.name, scruple::grains(grains));
                shared.flash(Flash::Ok(said));
                shell::go(&headers, &target.home())
            }
            // The money left. It's finished from the wallet, never by
            // zapping again.
            Err(p) if p.is_paid() => {
                shared.flash(Flash::Error(scruple::problem(p).into()));
                shell::go(&headers, scruple::HOME)
            }
            Err(p) => {
                let why = failed(scruple::problem(p));
                let step = Step::Problem(&why);
                shared.zap_codes.lock().unwrap().release(&typed.once);
                sheet(&shared, &target, &ways, &typed, Unit::Grains.tab(), step)
            }
        }
    };
    signer::work(
        app,
        work,
        Box::new(move |app| {
            app.flash(Flash::Error(SLOW_SCRUPLE.into()));
            shell::go(&late, &home)
        }),
    )
    .await
}

const SLOW_SCRUPLE: &str = "Your zap is taking a while and may still go through. Check your Scruple wallet's recent payments before you try again.";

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

/// The saved amounts and the one-tap switch, for the sheet and Settings.
/// `at` is where it sits, so a change comes back there.
pub fn editor(at: &str, typed: &Typed, step: Option<Result<&str, &str>>) -> Markup {
    let prefs = settings::prefs();
    let unit = typed.unit();
    let saved = unit.saved(&prefs);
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
                        span { (unit.words(p.amount)) @if !p.message.is_empty() { span class="muted" { " · " (p.message) } } }
                        form method="post" action="/zap/amounts" {
                            (keep)
                            button type="submit" class="quiet" name="remove" value=(p.amount)
                                aria-label={ "Remove " (unit.words(p.amount)) } { "Remove" }
                        }
                    }
                }
            }
            @if full {
                p class="settings-hint" { "That's all " (PRESET_CAP) ". Remove one to add another." }
            } @else {
                form class="zap-add" method="post" action="/zap/amounts" {
                    (keep)
                    label { span { "Amount" } input type="text" name="new_amount" inputmode="numeric" autocomplete="off" required maxlength="16"; }
                    label { span { "Message" } input type="text" name="new_message" maxlength=(MESSAGE_CAP) autocomplete="off" placeholder="Optional"; }
                    button type="submit" { "Add" }
                }
            }
            // One tap is always Lightning.
            @if unit == Unit::Sats {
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
}

fn editor_page(
    app: &App,
    target: &Target,
    typed: &Typed,
    step: Option<Result<&str, &str>>,
) -> Response {
    let body = html! {
        div id="zap-sheet" class="zap-sheet" {
            (back_to(&target.sheet(), typed, typed.unit().tab(), "Done"))
            p class="settings-hint" { (typed.unit().editor_hint()) }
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
    new_amount: String,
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
    let unit = f.typed.unit();
    let mut list = unit.saved(&settings::prefs());
    let said = if let Ok(gone) = f.remove.parse::<u64>() {
        list.retain(|p| p.amount != gone);
        "Amount removed."
    } else {
        let amount = unit.amount(&f.new_amount).ok_or(unit.not_an_amount())?;
        let message = f.new_message.trim().to_string();
        if message.chars().count() > MESSAGE_CAP {
            return Err(format!("A message can be up to {MESSAGE_CAP} characters."));
        }
        // The same amount again changes its message.
        if let Some(p) = list.iter_mut().find(|p| p.amount == amount) {
            p.message = message;
        } else if list.len() < PRESET_CAP {
            list.push(ZapPreset { amount, message });
        } else {
            return Err(format!(
                "You can save {PRESET_CAP} amounts. Remove one first."
            ));
        }
        "Amount saved."
    };
    settings::update_prefs(|p| match unit {
        Unit::Sats => p.zap_presets = list,
        Unit::Grains => p.zap_grain_presets = list,
    })
    .map_err(|_| "Couldn't save that.")?;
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
            scruple: None,
            scruple_unsure: false,
            only_lightning: false,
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
        assert_eq!(Unit::Sats.amount("21"), Some(21));
        assert_eq!(Unit::Sats.amount("2,100"), Some(2100));
        assert_eq!(Unit::Sats.amount(" 1 000 "), Some(1000));
        assert_eq!(Unit::Sats.amount("0"), None);
        assert_eq!(Unit::Sats.amount("1.5"), None);
        assert_eq!(Unit::Sats.amount("-5"), None);
        assert_eq!(Unit::Sats.amount("abc"), None);
        assert_eq!(Unit::Sats.amount("100000001"), None);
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

    /// Picking a saved amount brings back a sheet that may have paid.
    #[test]
    fn a_sheet_that_paid_says_so_when_it_comes_back() {
        let mut codes = Codes::default();
        assert_eq!(codes.reopened(""), None);
        let a = codes.issue();
        assert_eq!(codes.reopened(&a), None);
        assert_eq!(codes.keep_or_issue(&a), a, "still one payment");
        codes.take(&a);
        assert_eq!(codes.reopened(&a), Some(STARTED));
        // It turned out to have paid nothing.
        codes.release(&a);
        assert_eq!(codes.reopened(&a), None);
        assert_eq!(codes.take(&a), Code::Fresh);
        assert_eq!(codes.take(&a), Code::Used);
        codes.release("made up");
        assert_eq!(codes.look("made up"), Code::Unknown);
        assert_eq!(codes.reopened("from before a restart"), Some(OUT_OF_DATE));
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
        assert_eq!(ways(Some("a@b.c"), 1).open("", Have::default()), l);
        assert_eq!(ways(Some("a@b.c"), 1).open("other", Have::default()), o);
        assert_eq!(ways(Some("a@b.c"), 0).open("other", Have::default()), l);
        assert_eq!(ways(None, 2).open("lightning", Have::default()), o);
        assert_eq!(ways(None, 0).open("", Have::default()), None);
        // A split names its receivers, so the author needs no address.
        let split = Ways {
            split: 2,
            ..ways(None, 0)
        };
        assert_eq!(split.open("", Have::default()), l);
    }

    #[test]
    fn a_tab_you_have_a_wallet_for_opens_first() {
        let all = Ways {
            scruple: Some(Config::default()),
            ..ways(Some("a@b.c"), 1)
        };
        assert_eq!(all.tabs(), [Tab::Lightning, Tab::Scruple, Tab::Other]);
        let have = |lightning, scruple| Have { lightning, scruple };
        assert_eq!(all.open("", have(true, true)), Some(Tab::Lightning));
        assert_eq!(all.open("", have(false, true)), Some(Tab::Scruple));
        assert_eq!(all.open("", have(false, false)), Some(Tab::Lightning));
        assert_eq!(all.open("other", have(true, true)), Some(Tab::Other));
        // With only a Scruple wallet, it waits to hear if they take that.
        let looking = Ways {
            looking: true,
            ..ways(Some("a@b.c"), 0)
        };
        assert!(looking.worth_waiting("", have(false, true)));
        assert!(!looking.worth_waiting("", have(true, true)));
        assert!(!looking.worth_waiting("lightning", have(false, true)));
        assert!(!all.worth_waiting("scruple", have(true, true)));
    }

    #[test]
    fn grains_have_limits_of_their_own() {
        let grains = |n: &str, sure: &str| {
            let mut f = form("21", "", sure);
            f.typed.grains = n.into();
            f.typed.unit = "grains".into();
            check(&f)
        };
        assert_eq!(grains("1,000,000", ""), Check::Send(1_000_000));
        assert_eq!(grains("1000001", ""), Check::Ask(1_000_001));
        assert_eq!(grains("200000000", "200000000"), Check::Send(200_000_000));
        assert!(matches!(grains("0", ""), Check::Problem(_)));
    }

    #[test]
    fn a_saved_message_never_replaces_yours() {
        let saved = [
            ZapPreset {
                amount: 21,
                message: "Thanks".into(),
            },
            ZapPreset {
                amount: 100,
                message: "Great post".into(),
            },
            ZapPreset {
                amount: 500,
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

    /// Every step carries what you typed in fields the next one reads.
    #[test]
    fn the_sheet_reads_back_what_it_sends() {
        let sent = Typed {
            sats: "2100".into(),
            grains: "5000".into(),
            unit: "grains".into(),
            message: "Hi there".into(),
            anon: "1".into(),
            once: "ab".into(),
        };
        let markup = sent.hidden().into_string();
        let fields: Vec<(String, String)> = markup
            .split("<input")
            .skip(1)
            .map(|i| {
                let of = |k: &str| {
                    let from = i.split(&format!("{k}=\"")).nth(1).unwrap();
                    from.split('"').next().unwrap().to_string()
                };
                (of("name"), of("value"))
            })
            .collect();
        let body = serde_urlencoded::to_string(fields).unwrap();
        let f: ZapForm = serde_urlencoded::from_str(&body).unwrap();
        assert_eq!(
            (f.typed.sats.as_str(), f.typed.grains.as_str()),
            ("2100", "5000")
        );
        assert_eq!(
            (f.typed.message.as_str(), f.typed.once.as_str()),
            ("Hi there", "ab")
        );
        assert!(f.typed.anonymous() && f.typed.unit() == Unit::Grains);
        let q: SheetQuery = serde_urlencoded::from_str(&body).unwrap();
        assert_eq!((q.once.as_str(), q.grains.as_deref()), ("ab", Some("5000")));
        let bolt: ZapForm = serde_urlencoded::from_str("").unwrap();
        assert!(bolt.from.is_empty() && !bolt.typed.anonymous());
    }
}
