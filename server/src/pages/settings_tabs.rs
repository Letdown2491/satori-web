//! Settings as the tabs all three apps share (#32): Feed, Posting,
//! Relays, Wallet, Appearance, Privacy and Data. Wide screens show them as
//! tabs, as desktop does; phones open on the list of groups and each one
//! opens on its own, as Android does. The web leaves out what it has no
//! feature for, but never renames or reorders a group.
//!
//! Rows follow desktop: a name, a muted sentence under it, and the control
//! on the right. Each group has a small heading and a sentence saying what
//! it does. Everything here works without JavaScript: each control is a
//! form that saves and comes back to the same tab.

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Multipart, Query, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::manager::FeedEvent;
use serde::Deserialize;

use crate::core_prefs;
use crate::form::Form;
use crate::pages::settings::{PRIVACY_MODES, Theme, mode_name, prefs, theme};
use crate::render::{self, sentence};
use crate::shell::{self, Nav};
use crate::signer::{self, Outcome};
use crate::state::{App, Flash, Shared};

/// The tabs, in the order all three apps use.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Feed,
    Posting,
    Relays,
    Wallet,
    Appearance,
    Privacy,
    Data,
}

impl Tab {
    pub const ALL: [Tab; 7] = [
        Tab::Feed,
        Tab::Posting,
        Tab::Relays,
        Tab::Wallet,
        Tab::Appearance,
        Tab::Privacy,
        Tab::Data,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Tab::Feed => "feed",
            Tab::Posting => "posting",
            Tab::Relays => "relays",
            Tab::Wallet => "wallet",
            Tab::Appearance => "appearance",
            Tab::Privacy => "privacy",
            Tab::Data => "data",
        }
    }

    pub fn parse(s: &str) -> Option<Tab> {
        Tab::ALL.into_iter().find(|t| t.key() == s)
    }

    fn name(self) -> &'static str {
        match self {
            Tab::Feed => "Feed",
            Tab::Posting => "Posting",
            Tab::Relays => "Relays",
            Tab::Wallet => "Wallet",
            Tab::Appearance => "Appearance",
            Tab::Privacy => "Privacy",
            Tab::Data => "Data",
        }
    }

    /// What the group holds, for the phone's list of groups.
    fn summary(self) -> &'static str {
        match self {
            Tab::Feed => "What your feed shows, filters, trust and notifications",
            Tab::Posting => "The undo window, media servers and bookmarks",
            Tab::Relays => "Where your posts go and come from",
            Tab::Wallet => "Your wallet and zap amounts",
            Tab::Appearance => "Theme and text size",
            Tab::Privacy => "Tor and your signer",
            Tab::Data => "Backup, storage and about",
        }
    }
}

/// Back to `tab`, as the whole page, with or without JavaScript.
pub fn to(tab: Tab) -> Response {
    let url = format!("/settings?tab={}", tab.key());
    shell::whole_page(Redirect::to(&url).into_response(), &url)
}

/// Back to `tab` as a fresh page load, for a setting that lives on the
/// page's root element (theme, text size), which swapping the body would
/// leave as it was.
pub fn reload(headers: &axum::http::HeaderMap, tab: Tab) -> Response {
    let url = format!("/settings?tab={}", tab.key());
    if shell::is_helm_request(headers) {
        let mut res = ().into_response();
        if let Ok(v) = HeaderValue::from_str(&url) {
            res.headers_mut().insert("H-Redirect", v);
        }
        return res;
    }
    Redirect::to(&url).into_response()
}

/// The tab a form came from, Feed when it didn't say.
fn tab_of(s: Option<&str>) -> Tab {
    s.and_then(Tab::parse).unwrap_or(Tab::Feed)
}

#[derive(Deserialize, Default)]
pub struct SettingsQuery {
    tab: Option<String>,
}

/// GET /settings: the tab asked for. Without one, phones see the list of
/// groups and wide screens the Feed tab.
pub async fn page(State(app): State<Shared>, Query(q): Query<SettingsQuery>) -> Response {
    let chosen = q.tab.as_deref().and_then(Tab::parse);
    let tab = chosen.unwrap_or(Tab::Feed);
    let body_html = match tab {
        Tab::Feed => feed_tab(&app),
        Tab::Posting => posting_tab(&app).await,
        Tab::Relays => relays_tab(&app).await,
        Tab::Wallet => wallet_tab(&app),
        Tab::Appearance => appearance_tab(),
        Tab::Privacy => privacy_tab(&app),
        Tab::Data => data_tab(&app).await,
    };
    let body = html! {
        div class={ "settings " @if chosen.is_none() { "at-index" } @else { "at-tab" } } {
            nav class="settings-tabs" aria-label="Settings" {
                @for t in Tab::ALL {
                    a href={ "/settings?tab=" (t.key()) } aria-current=[(t == tab).then_some("page")] {
                        span class="tab-name" { (t.name()) }
                        span class="tab-summary" { (t.summary()) }
                    }
                }
            }
            div class="settings-body" {
                h2 class="visually-hidden" { (tab.name()) }
                (body_html)
            }
        }
    };
    // Wide screens always say Settings, with the tabs under it. A phone's
    // tab page is named for its group, and its Back goes to the list.
    let (title, heading, back) = match chosen {
        Some(t) => (
            format!("{} · Settings", t.name()),
            html! { h1 { span class="wide-only" { "Settings" } span class="phone-only" { (t.name()) } } },
            "/settings",
        ),
        None => ("Settings".to_string(), html! { h1 { "Settings" } }, "/"),
    };
    shell::page_with_back(&app, &title, Nav::None, Some(heading), back, body)
}

// --- building blocks ---------------------------------------------------------

/// A group: its small heading, the sentence saying what it does, its rows.
fn group(title: &str, what: &str, rows: Markup) -> Markup {
    let id = format!("g-{}", title.to_lowercase().replace([' ', ','], "-"));
    html! {
        section class="settings-section" aria-labelledby=(id) {
            h3 id=(id) class="settings-group" { (title) }
            p class="settings-hint pad" { (what) }
            (rows)
        }
    }
}

/// A row with a switch: its name, the sentence under it, and the switch.
/// The switch is a form that posts the new state to `action`.
fn switch_row(
    name: &str,
    hint: &str,
    on: bool,
    action: &str,
    fields: &[(&str, &str)],
    tab: Tab,
) -> Markup {
    html! {
        form class="settings-row switch-row" method="post" action=(action) {
            div {
                p { (name) }
                @if !hint.is_empty() { p class="settings-hint" { (hint) } }
            }
            @for (k, v) in fields { input type="hidden" name=(k) value=(v); }
            input type="hidden" name="on" value=(if on { "false" } else { "true" });
            input type="hidden" name="tab" value=(tab.key());
            button type="submit" class="switch" role="switch" aria-checked=(if on { "true" } else { "false" }) aria-label=(name) {}
        }
    }
}

/// A row that only says something: a name and what it is.
fn info_row(name: &str, value: &str) -> Markup {
    html! {
        div class="settings-row" {
            div {
                p { (name) }
                p class="settings-hint" { (value) }
            }
        }
    }
}

/// A list of things to remove, then an Add row with a field.
fn list_rows(
    items: &[(String, String)],
    remove: &str,
    add: Option<(&str, &str, &str)>,
    fields: &[(&str, &str)],
    tab: Tab,
) -> Markup {
    html! {
        @for (value, shown) in items {
            form class="settings-row" method="post" action=(remove) {
                span class="settings-value" { (shown) }
                @for (k, v) in fields { input type="hidden" name=(k) value=(v); }
                input type="hidden" name="value" value=(value);
                input type="hidden" name="add" value="false";
                input type="hidden" name="tab" value=(tab.key());
                button class="quiet remove" aria-label={ "Remove " (shown) } { "×" }
            }
        }
        @if let Some((action, label, placeholder)) = add {
            form class="settings-row add-rule" method="post" action=(action) {
                @for (k, v) in fields { input type="hidden" name=(k) value=(v); }
                input type="hidden" name="add" value="true";
                input type="hidden" name="tab" value=(tab.key());
                label class="visually-hidden" { (label) }
                input type="text" name="value" required placeholder=(placeholder) autocomplete="off" aria-label=(label);
                button class="primary" { "Add" }
            }
        }
    }
}

// --- Feed --------------------------------------------------------------------

fn feed_tab(app: &App) -> Markup {
    let hidden = core_prefs::hidden_kinds();
    let machine = satori_core::store::machine_notes_hidden();
    let words = satori_core::filter::words();
    let hashtags = satori_core::filter::hashtags();
    let patterns = satori_core::filter::patterns();
    let spam_on = core_prefs::get_bool("spam_signals", true);
    let dedup_on = core_prefs::get_bool("dedup_enabled", true);
    let spammers = app.core.spam_report();
    let tier_on = core_prefs::get_bool("notif_wot_tier", true);
    let collapse_on = core_prefs::get_bool("thread_collapse", true);
    let reactions_on = core_prefs::get_bool("reactionNotifs", false);
    let attestr = prefs().attestr_relay;
    let paused = app
        .new_posts_paused
        .load(std::sync::atomic::Ordering::Relaxed);
    let pill_hidden = prefs().new_posts_hidden;
    let status = match app.core.wot_status() {
        satori_core::wot::WotStatus::SignedOut => {
            "Signed out, so nobody counts as in your network.".to_string()
        }
        satori_core::wot::WotStatus::OverCap => {
            "You follow too many people for Satori to work out your network, so it's off."
                .to_string()
        }
        satori_core::wot::WotStatus::Live(follows, qualified, _) => format!(
            "From the {follows} people you follow, {qualified} more count as in your network."
        ),
    };
    let tab = Tab::Feed;
    html! {
        (group("Content", "What kinds of posts your feed shows. Applies the next time Home loads.", html! {
            (switch_row("Hide machine notes", "Notes whose whole text is data that apps send each other, not something anyone wrote.", machine, "/settings/pref", &[("key", "machine_notes_hidden")], tab))
            @for (label, kinds) in satori_core::store::CATALOG.iter() {
                @let shown = !kinds.iter().any(|k| hidden.contains(k));
                @let list = kinds.iter().map(u16::to_string).collect::<Vec<_>>().join(",");
                (switch_row(label, "", shown, "/settings/kinds", &[("kinds", &list)], tab))
            }
        }))
        (group("New posts", "What happens when new posts arrive while you read.", html! {
            (switch_row(
                "New posts button",
                if pill_hidden { "Hidden." } else if paused { "Hidden until Satori restarts." } else { "Shown at the top of Home when posts arrive." },
                !(pill_hidden || paused),
                "/settings/new-posts", &[], tab))
        }))
        (group("Filters", "Posts with these words, hashtags or patterns don't show. Muted accounts are on the Network page.", html! {
            p class="settings-label" { "Muted words" }
            (list_rows(&words.iter().map(|w| (w.clone(), w.clone())).collect::<Vec<_>>(), "/settings/mute-rule", Some(("/settings/mute-rule", "Add a muted word", "A word or phrase")), &[("rule", "word")], tab))
            p class="settings-label" { "Muted hashtags" }
            (list_rows(&hashtags.iter().map(|w| (w.clone(), format!("#{w}"))).collect::<Vec<_>>(), "/settings/mute-rule", Some(("/settings/mute-rule", "Add a muted hashtag", "#hashtag")), &[("rule", "hashtag")], tab))
            p class="settings-label" { "Patterns" }
            p class="settings-hint pad" { "Regular expressions, matched against a post's text, ignoring case." }
            (list_rows(&patterns.iter().map(|w| (w.clone(), w.clone())).collect::<Vec<_>>(), "/settings/pattern", Some(("/settings/pattern", "Add a pattern", "spam\\s+link")), &[], tab))
            p class="settings-label" { a href="/network?tab=muted" { "Muted accounts" } }
        }))
        (group("Spam signals", "Checks that need no word lists. They only hold back people outside your network.", html! {
            (switch_row("Lookalike letters and copied messages", "Holds back posts that swap in lookalike letters to dodge filters, and messages copied from template spam.", spam_on, "/settings/pref", &[("key", "spam_signals")], tab))
            (switch_row("Repeated posts", "Hides people who post the same thing again and again.", dedup_on, "/settings/pref", &[("key", "dedup_enabled")], tab))
            @if !spammers.is_empty() {
                p class="settings-label" { "Hidden for repeating themselves" }
                @for s in &spammers {
                    @let pk = PublicKey::from_hex(&s.pubkey).ok();
                    form class="settings-row" method="post" action="/settings/unhide-spammer" {
                        div {
                            p { @if let Some(pk) = pk { a href={ "/p/" (render::npub(&pk)) } { (render::short_key(&pk)) } } @else { (s.pubkey) } }
                            p class="settings-hint" { (s.count) " repeated posts" }
                        }
                        input type="hidden" name="who" value=(s.pubkey);
                        input type="hidden" name="tab" value=(tab.key());
                        button class="quiet" { "Show again" }
                    }
                }
            }
        }))
        (group("Trust", "Ten or more of the people you follow following someone puts them in your network.", html! {
            (info_row("Your network", &status))
            (switch_row("Hold back notifications from outside your network", "They wait in a hidden list on Notifications that says why.", tier_on, "/settings/pref", &[("key", "notif_wot_tier")], tab))
            (switch_row("Fold replies from outside your network", "They sit at the end of a thread behind a closed line.", collapse_on, "/settings/pref", &[("key", "thread_collapse")], tab))
            (switch_row(
                "Also use Attestr's relay for attestations",
                "Profiles also look for attestations on relay.attestr.xyz, which collects them from public relays, and your vouches go there too. It's a relay you didn't choose: each profile you open tells it whose attestations you're looking at.",
                attestr, "/settings/attestr-relay", &[], tab))
        }))
        (group("Notifications", "What Notifications shows.", html! {
            (switch_row("Show reactions", "Likes and emoji reactions to your posts.", reactions_on, "/settings/pref", &[("key", "reactionNotifs")], tab))
        }))
    }
}

/// The switches /settings/pref may change, and their defaults.
const PREF_SWITCHES: [(&str, bool, &str); 7] = [
    ("machine_notes_hidden", false, "Machine notes"),
    ("spam_signals", true, "Spam signals"),
    ("dedup_enabled", true, "Repeated posts"),
    ("notif_wot_tier", true, "Holding back notifications"),
    ("thread_collapse", true, "Folding replies"),
    ("reactionNotifs", false, "Reactions in notifications"),
    ("bookmarkPublic", false, "Public bookmarks"),
];

#[derive(Deserialize)]
pub struct PrefForm {
    key: String,
    on: bool,
    tab: Option<String>,
}

/// POST /settings/pref: one of the core's switches.
pub async fn set_pref(State(app): State<Shared>, Form(f): Form<PrefForm>) -> Response {
    let tab = tab_of(f.tab.as_deref());
    let Some((key, _, label)) = PREF_SWITCHES.iter().find(|(k, ..)| *k == f.key) else {
        app.flash(Flash::Error("That isn't a setting.".into()));
        return to(tab);
    };
    match core_prefs::set(&app.core, key, f.on.into()) {
        Ok(()) => app.flash(Flash::Ok(format!(
            "{label} {}.",
            if f.on { "on" } else { "off" }
        ))),
        Err(e) => app.flash(Flash::Error(format!(
            "Couldn't save that. {}",
            sentence(&e.to_string())
        ))),
    }
    to(tab)
}

#[derive(Deserialize)]
pub struct KindsForm {
    kinds: String,
    /// Shown after the change.
    on: bool,
    tab: Option<String>,
}

/// POST /settings/kinds: show or hide a kind of post in the feed.
pub async fn set_kinds(State(app): State<Shared>, Form(f): Form<KindsForm>) -> Response {
    let tab = tab_of(f.tab.as_deref());
    let kinds: Vec<u16> = f
        .kinds
        .split(',')
        .filter_map(|k| k.trim().parse().ok())
        .filter(|k| {
            satori_core::store::CATALOG
                .iter()
                .any(|(_, ks)| ks.contains(k))
        })
        .collect();
    if kinds.is_empty() {
        app.flash(Flash::Error("That isn't a kind of post.".into()));
        return to(tab);
    }
    if let Err(e) = core_prefs::set_kinds_hidden(&app.core, &kinds, !f.on) {
        app.flash(Flash::Error(format!(
            "Couldn't save that. {}",
            sentence(&e.to_string())
        )));
    }
    to(tab)
}

#[derive(Deserialize)]
pub struct PatternForm {
    value: String,
    add: bool,
    tab: Option<String>,
}

/// POST /settings/pattern: add or remove a regular expression.
pub async fn pattern(State(app): State<Shared>, Form(f): Form<PatternForm>) -> Response {
    let tab = tab_of(f.tab.as_deref());
    let value = f.value.trim().to_string();
    let mut list = satori_core::filter::patterns();
    if f.add {
        if let Err(e) = satori_core::filter::validate_pattern(&value) {
            app.flash(Flash::Error(format!(
                "That pattern doesn't work. {}",
                sentence(&e)
            )));
            return to(tab);
        }
        if !list.contains(&value) {
            list.push(value);
        }
    } else {
        list.retain(|p| *p != value);
    }
    match core_prefs::set(&app.core, "filter_regex", serde_json::json!(list)) {
        Ok(()) => {}
        Err(e) => app.flash(Flash::Error(format!(
            "Couldn't save that. {}",
            sentence(&e.to_string())
        ))),
    }
    to(tab)
}

#[derive(Deserialize)]
pub struct WhoForm {
    who: String,
    tab: Option<String>,
}

/// POST /settings/unhide-spammer: show someone held back for repeating.
pub async fn unhide_spammer(State(app): State<Shared>, Form(f): Form<WhoForm>) -> Response {
    app.core.unhide_spammer(&f.who);
    app.flash(Flash::Ok("They show again.".into()));
    to(tab_of(f.tab.as_deref()))
}

// --- Posting -----------------------------------------------------------------

/// The undo window's choices, in seconds; 0 publishes at once.
const UNDO_CHOICES: [u32; 5] = [0, 5, 10, 20, 30];

async fn posting_tab(app: &App) -> Markup {
    let all = core_prefs::read();
    let undo_on = all
        .get("undo_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let undo_secs = all
        .get("undo_seconds")
        .and_then(|v| v.as_u64())
        .unwrap_or(5) as u32;
    let current = if undo_on { undo_secs } else { 0 };
    let public = core_prefs::get_bool("bookmarkPublic", false);
    let media_servers = {
        let mut rx = app.core.fetch_media_servers();
        let wait = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(ev) = rx.recv().await {
                if let FeedEvent::MediaServers(list) = ev {
                    return list;
                }
            }
            Vec::new()
        });
        wait.await.unwrap_or_default()
    };
    let tab = Tab::Posting;
    html! {
        (group("Composing", "Posts wait a moment before they go out, so you can take one back.", html! {
            form class="settings-row" method="post" action="/settings/undo" {
                div {
                    p { "Undo window" }
                    p class="settings-hint" { @if current == 0 { "Posts publish at once." } @else { "Posts wait " (current) " seconds before they go out." } }
                }
                input type="hidden" name="tab" value=(tab.key());
                label class="visually-hidden" for="undo-seconds" { "Undo window" }
                select id="undo-seconds" name="seconds" {
                    @for s in UNDO_CHOICES {
                        option value=(s) selected[s == current] { @if s == 0 { "Off" } @else { (s) " seconds" } }
                    }
                }
                button { "Save" }
            }
        }))
        (group("Media servers", &format!("Where your pictures and videos are stored (Blossom). Each upload goes to all of them, so a picture outlives any one server. Without any, Satori uses {}.", satori_core::upload::DEFAULT_BLOSSOM_SERVER.trim_start_matches("https://")), html! {
            form class="settings-row stack" method="post" action="/settings/media-servers" {
                label for="media-servers" class="visually-hidden" { "Media servers, one per line" }
                textarea id="media-servers" name="servers" rows="3" placeholder="https://blossom.example.com" { (media_servers.join("\n")) }
                button class="primary" { "Publish media server list" }
            }
        }))
        (group("Bookmarks", "Bookmarks are private, encrypted to you. Public ones are a list other apps can show.", html! {
            (switch_row("The bookmark button writes public bookmarks", "Anyone can see what you bookmark this way.", public, "/settings/pref", &[("key", "bookmarkPublic")], tab))
        }))
    }
}

#[derive(Deserialize)]
pub struct UndoForm {
    seconds: u32,
    tab: Option<String>,
}

/// POST /settings/undo: the undo window, 0 for off.
pub async fn set_undo(State(app): State<Shared>, Form(f): Form<UndoForm>) -> Response {
    let tab = tab_of(f.tab.as_deref());
    let seconds = f.seconds.min(30);
    let enabled = seconds > 0;
    let saved = core_prefs::set(&app.core, "undo_enabled", enabled.into()).and_then(|()| {
        if enabled {
            core_prefs::set(&app.core, "undo_seconds", seconds.into())
        } else {
            Ok(())
        }
    });
    match saved {
        Ok(()) => {
            let kept = if enabled { seconds } else { 5 };
            app.core.set_undo(enabled, kept);
            app.flash(Flash::Ok(if enabled {
                format!("Posts now wait {seconds} seconds.")
            } else {
                "Posts now publish at once.".into()
            }));
        }
        Err(e) => app.flash(Flash::Error(format!(
            "Couldn't save that. {}",
            sentence(&e.to_string())
        ))),
    }
    to(tab)
}

// --- Relays ------------------------------------------------------------------

async fn relays_tab(app: &App) -> Markup {
    let (read, write) = app.core.current_relays();
    let mut all: Vec<String> = read.iter().chain(write.iter()).cloned().collect();
    all.sort();
    all.dedup();
    let dm_relays = {
        let mut rx = app.core.dm_relays();
        tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .ok()
            .flatten()
            .unwrap_or_default()
    };
    let private = {
        let mut rx = app.core.private_relay_list();
        tokio::time::timeout(Duration::from_secs(4), rx.recv())
            .await
            .ok()
            .flatten()
    };
    let (search_notes, search_people) = satori_core::manager::Core::search_relays();
    let direct = satori_core::net_guard::direct_relays();
    let health: HashMap<String, satori_core::relay_latency::RelayHealth> =
        satori_core::manager::Core::relay_health()
            .into_iter()
            .map(|h| (h.url.clone(), h))
            .collect();
    let tab = Tab::Relays;
    html! {
        (group("Relays", "Where your posts go (write) and where Satori reads from (read), published as your relay list (NIP-65) so others can find your posts.", html! {
            form class="relay-list" method="post" action="/settings/relays" {
                input type="hidden" name="tab" value=(tab.key());
                @for url in &read { input type="hidden" name="seen_read" value=(url); }
                @for url in &write { input type="hidden" name="seen_write" value=(url); }
                @if all.is_empty() {
                    p class="settings-hint pad" { "No relays yet. Add one below." }
                }
                table class="relay-table" {
                    thead { tr { th scope="col" { "Relay" } th scope="col" { "Read" } th scope="col" { "Write" } th scope="col" { span class="visually-hidden" { "Health" } } } }
                    tbody {
                        @for url in &all {
                            tr {
                                td class="relay-url" { (url.trim_start_matches("wss://")) }
                                td { input type="checkbox" name="read" value=(url) checked[read.contains(url)] aria-label={ "Read from " (url) }; }
                                td { input type="checkbox" name="write" value=(url) checked[write.contains(url)] aria-label={ "Write to " (url) }; }
                                td class="settings-hint" {
                                    @match health.get(url) {
                                        Some(h) if h.read_dead || h.write_dead => { "not answering" }
                                        Some(h) if h.n > 0 => { (h.ms) " ms" }
                                        _ => {}
                                    }
                                }
                            }
                        }
                    }
                }
                div class="settings-row add-rule" {
                    label class="visually-hidden" for="add-relay" { "Add a relay" }
                    input id="add-relay" type="text" name="add" placeholder="wss://relay.example.com" autocomplete="off";
                }
                div class="settings-row buttons" {
                    a class="button quiet" href="/settings?tab=relays" { "Reload" }
                    button class="primary" { "Publish relay list" }
                }
            }
        }))
        (group("Private relays", "Where your drafts sync, encrypted. Without any, they use your write relays.", html! {
            @match &private {
                Some(Ok(list)) => {
                    form class="settings-row stack" method="post" action="/settings/private-relays" {
                        input type="hidden" name="tab" value=(tab.key());
                        input type="hidden" name="seen" value=(list.urls.join("\n"));
                        label for="private-relays" class="visually-hidden" { "Private relays, one per line" }
                        textarea id="private-relays" name="relays" rows="3" placeholder="wss://relay.example.com" { (list.urls.join("\n")) }
                        button class="primary" { "Save private relays" }
                    }
                }
                Some(Err(e)) => { p class="settings-hint pad" { "Couldn't check your private relays. " (sentence(e)) } }
                None => { p class="settings-hint pad" { "Your signer hasn't answered yet, so your private relays can't be shown. Reload to try again." } }
            }
        }))
        (group("Message relays", "Where people send you direct messages. Without any, Satori uses your read relays, but other apps may not find you.", html! {
            form class="settings-row stack" method="post" action="/settings/dm-relays" {
                label for="dm-relays" class="visually-hidden" { "Message relays, one per line" }
                textarea id="dm-relays" name="relays" rows="3" placeholder="wss://relay.example.com" { (dm_relays.join("\n")) }
                button class="primary" { "Publish message relays" }
            }
        }))
        (group("Search relays", "Search asks these relays, which keep an index (NIP-50). Leave a list empty for Satori's choice. Kept on this server only.", html! {
            form class="settings-row stack" method="post" action="/settings/search-relays" {
                label for="search-notes" { "For posts" }
                textarea id="search-notes" name="notes" rows="3" placeholder="wss://search.example.com" { (search_notes.join("\n")) }
                label for="search-people" { "For people" }
                textarea id="search-people" name="people" rows="3" placeholder="wss://search.example.com" { (search_people.join("\n")) }
                button { "Save" }
            }
        }))
        @if !direct.is_empty() {
            (group("Direct-relay exemptions", "Addresses on a private network you allowed from a wallet or signer link. They connect directly, without the usual checks. Revoke one to check it again.", html! {
                (list_rows(&direct.iter().map(|h| (h.clone(), h.clone())).collect::<Vec<_>>(), "/settings/revoke-direct", None, &[], tab))
            }))
        }
    }
}

/// POST /settings/relays: publish the relay list. The form carries the
/// lists it was drawn from, so a newer list from another app is never
/// replaced unseen (D134).
pub async fn set_relays(
    State(app): State<Shared>,
    Form(pairs): Form<Vec<(String, String)>>,
) -> Response {
    let mut seen = (Vec::new(), Vec::new());
    let mut read = BTreeSet::new();
    let mut write = BTreeSet::new();
    let mut added = None;
    let mut tab = Tab::Relays;
    for (k, v) in pairs {
        match k.as_str() {
            "seen_read" => seen.0.push(v),
            "seen_write" => seen.1.push(v),
            // Only relay addresses get into the list, whatever a form says.
            "read" => {
                if let Some(url) = crate::pages::relays::relay_url(&v) {
                    read.insert(url);
                }
            }
            "write" => {
                if let Some(url) = crate::pages::relays::relay_url(&v) {
                    write.insert(url);
                }
            }
            "add" if !v.trim().is_empty() => added = Some(v.trim().to_string()),
            "tab" => tab = tab_of(Some(&v)),
            _ => {}
        }
    }
    if let Some(word) = added {
        let Some(url) = crate::pages::relays::relay_url(&word) else {
            app.flash(Flash::Error(format!("{word} isn't a relay address.")));
            return to(tab);
        };
        read.insert(url.clone());
        write.insert(url);
    }
    if read.is_empty() || write.is_empty() {
        app.flash(Flash::Error(
            "Keep at least one relay to read from and one to write to.".into(),
        ));
        return to(tab);
    }
    let rx = app.core.set_relays(
        seen,
        read.into_iter().collect(),
        write.into_iter().collect(),
    );
    let render: signer::Render = Box::new(move |app, outcome| {
        settle(
            app,
            outcome,
            "Relay list published.",
            "publish your relay list",
        );
        to(tab)
    });
    signer::publish(&app, rx, render).await
}

#[derive(Deserialize)]
pub struct PrivateRelaysForm {
    relays: String,
    seen: String,
    tab: Option<String>,
}

/// POST /settings/private-relays: replace the private relays, only when
/// they're still the ones the form showed.
pub async fn set_private_relays(
    State(app): State<Shared>,
    Form(f): Form<PrivateRelaysForm>,
) -> Response {
    let tab = tab_of(f.tab.as_deref());
    let mut urls: Vec<String> = Vec::new();
    for word in f.relays.split(|c: char| c.is_whitespace() || c == ',') {
        if word.is_empty() {
            continue;
        }
        let Some(url) = crate::pages::relays::relay_url(word) else {
            app.flash(Flash::Error(format!("{word} isn't a relay address.")));
            return to(tab);
        };
        if !urls.contains(&url) {
            urls.push(url);
        }
    }
    let current = {
        let mut rx = app.core.private_relay_list();
        tokio::time::timeout(Duration::from_secs(8), rx.recv())
            .await
            .ok()
            .flatten()
    };
    let list = match current {
        Some(Ok(list)) => list,
        Some(Err(e)) => {
            app.flash(Flash::Error(format!(
                "Couldn't check your private relays. {}",
                sentence(&e)
            )));
            return to(tab);
        }
        None => {
            app.flash(Flash::Error(
                "Your signer didn't answer, so nothing changed. Try again.".into(),
            ));
            return to(tab);
        }
    };
    let seen: Vec<&str> = f.seen.lines().filter(|l| !l.is_empty()).collect();
    if list.urls.iter().map(String::as_str).collect::<Vec<_>>() != seen {
        app.flash(Flash::Error(
            "Your private relays changed in another app. Here they are now; make your change again.".into(),
        ));
        return to(tab);
    }
    let rx = app.core.set_private_relays(list, urls);
    let render: signer::Render = Box::new(move |app, outcome| {
        settle(
            app,
            outcome,
            "Private relays saved.",
            "save your private relays",
        );
        to(tab)
    });
    signer::publish(&app, rx, render).await
}

#[derive(Deserialize)]
pub struct ValueForm {
    value: String,
    tab: Option<String>,
}

/// POST /settings/revoke-direct: check an allowed private address again.
pub async fn revoke_direct(State(app): State<Shared>, Form(f): Form<ValueForm>) -> Response {
    satori_core::net_guard::disallow_direct_relay(&f.value);
    app.flash(Flash::Ok(format!(
        "{} is checked like any other address again.",
        f.value
    )));
    to(tab_of(f.tab.as_deref()))
}

// --- Wallet ------------------------------------------------------------------

fn wallet_tab(app: &App) -> Markup {
    let p = prefs();
    let presets = p.presets();
    let tab = Tab::Wallet;
    html! {
        (group("Wallet", "Connect a Lightning wallet (NIP-47) and the bolt on every post zaps.", html! {
            (crate::pages::wallet::section(app, crate::pages::wallet::From::Settings))
        }))
        (group("Zap presets", "The amounts the zap sheet offers. Add one from the sheet with + Save preset.", html! {
            @for preset in &presets {
                form class="settings-row" method="post" action="/settings/preset" {
                    span class="settings-value" { (preset.sats) " sats" @if !preset.message.is_empty() { span class="settings-hint" { " · " (preset.message) } } }
                    input type="hidden" name="sats" value=(preset.sats);
                    input type="hidden" name="tab" value=(tab.key());
                    button class="quiet remove" aria-label={ "Remove " (preset.sats) " sats" } { "×" }
                }
            }
            (switch_row(
                "Instant zap",
                &if p.zap_instant { format!("A tap on the bolt sends {} sats at once.", p.instant_sats()) } else { "A tap on the bolt opens the zap sheet.".to_string() },
                p.zap_instant, "/settings/instant", &[], tab))
        }))
    }
}

#[derive(Deserialize)]
pub struct PresetForm {
    sats: u64,
    tab: Option<String>,
}

/// POST /settings/preset: take a zap preset away.
pub async fn remove_preset(State(app): State<Shared>, Form(f): Form<PresetForm>) -> Response {
    let mut kept = prefs().presets();
    kept.retain(|p| p.sats != f.sats);
    match crate::pages::settings::update_prefs(|p| p.zap_presets = kept) {
        Ok(()) => app.flash(Flash::Ok("Preset removed.".into())),
        Err(_) => app.flash(Flash::Error("Couldn't save the presets.".into())),
    }
    to(tab_of(f.tab.as_deref()))
}

#[derive(Deserialize)]
pub struct OnForm {
    on: bool,
    tab: Option<String>,
}

/// POST /settings/instant: instant zap on or off.
pub async fn set_instant(State(app): State<Shared>, Form(f): Form<OnForm>) -> Response {
    match crate::pages::settings::update_prefs(|p| p.zap_instant = f.on) {
        Ok(()) => app.flash(Flash::Ok(
            if f.on {
                "Instant zap is on."
            } else {
                "Instant zap is off."
            }
            .into(),
        )),
        Err(_) => app.flash(Flash::Error("Couldn't save that.".into())),
    }
    to(tab_of(f.tab.as_deref()))
}

// --- Appearance --------------------------------------------------------------

/// Text sizes, as percentages of the default.
pub const TEXT_SCALES: [u32; 5] = [90, 100, 110, 125, 150];

fn appearance_tab() -> Markup {
    let theme = theme();
    let scale = prefs().text_scale;
    let tab = Tab::Appearance;
    html! {
        (group("Appearance", "Ink on paper, the day palette or the night one.", html! {
            form method="post" action="/settings/theme" class="settings-row" {
                input type="hidden" name="tab" value=(tab.key());
                fieldset class="theme-choice" {
                    legend { "Theme" }
                    @for (value, label) in [(Theme::Light, "Light"), (Theme::Dark, "Dark"), (Theme::System, "Match my device")] {
                        @let v = serde_json::to_value(value).unwrap();
                        label {
                            input type="radio" name="theme" value=(v.as_str().unwrap_or_default()) checked[theme == value];
                            " " (label)
                        }
                    }
                }
                button { "Save" }
            }
        }))
        (group("Text size", "Larger or smaller text everywhere in Satori. Your browser's own zoom works too.", html! {
            form method="post" action="/settings/text-size" class="settings-row" {
                input type="hidden" name="tab" value=(tab.key());
                fieldset class="theme-choice" {
                    legend { "Size" }
                    @for pct in TEXT_SCALES {
                        label {
                            input type="radio" name="percent" value=(pct) checked[scale == pct];
                            " " (pct) "%"
                        }
                    }
                }
                button { "Save" }
            }
            p class="text-sample pad" { "The quick brown fox jumps over the lazy dog." }
        }))
    }
}

#[derive(Deserialize)]
pub struct TextSizeForm {
    percent: u32,
    tab: Option<String>,
}

/// POST /settings/text-size.
pub async fn set_text_size(
    State(app): State<Shared>,
    headers: axum::http::HeaderMap,
    Form(f): Form<TextSizeForm>,
) -> Response {
    let tab = tab_of(f.tab.as_deref());
    if !TEXT_SCALES.contains(&f.percent) {
        app.flash(Flash::Error("That isn't one of the sizes.".into()));
        return to(tab);
    }
    match crate::pages::settings::update_prefs(|p| p.text_scale = f.percent) {
        Ok(()) => app.flash(Flash::Ok(format!("Text size set to {}%.", f.percent))),
        Err(e) => app.flash(Flash::Error(format!(
            "Couldn't save that. {}",
            sentence(&e.to_string())
        ))),
    }
    reload(&headers, tab)
}

// --- Privacy -----------------------------------------------------------------

fn privacy_tab(app: &App) -> Markup {
    let privacy = satori_core::privacy::privacy_mode();
    let tab = Tab::Privacy;
    html! {
        (group("Tor", "How this server connects to relays and media servers.", html! {
            form method="post" action="/settings/privacy" class="settings-row" {
                input type="hidden" name="tab" value=(tab.key());
                fieldset class="theme-choice privacy-choice" {
                    legend { "Connect through Tor" }
                    @for (value, label, hint) in PRIVACY_MODES {
                        label {
                            input type="radio" name="mode" value=(mode_name(value)) checked[privacy == value];
                            " " (label)
                            span class="settings-hint" { (hint) }
                        }
                    }
                }
                button { "Save" }
            }
            p class="settings-hint pad" {
                @if satori_core::tor::available() {
                    "Tor is set up. Relays and servers on .onion addresses always go through it."
                } @else {
                    "Tor isn't set up on this server (TOR_SOCKS), so Balanced and Strict have no effect yet, and .onion relays can't be reached."
                }
            }
        }))
        (group("Signer", "What signs your posts. Your key never touches Satori.", html! {
            (info_row(
                "Signer",
                if app.signer.in_browser() { "Your browser extension signs for you." } else { "Your signer app signs for you, through a bunker link." },
            ))
            @if let Some(pk) = app.core.pubkey() {
                (info_row("Signed in as", &render::npub(&pk)))
            }
        }))
    }
}

// --- Data --------------------------------------------------------------------

/// The feed history choices: (label, days), None keeping it all.
const RETENTION_CHOICES: [(&str, Option<u64>); 5] = [
    ("2 weeks", Some(14)),
    ("1 month", Some(30)),
    ("3 months", Some(90)),
    ("1 year", Some(365)),
    ("Forever", None),
];

fn dir_bytes(dir: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_bytes(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

pub fn bytes(n: u64) -> String {
    let mb = n as f64 / 1_000_000.0;
    if mb >= 1000.0 {
        format!("{:.1} GB", mb / 1000.0)
    } else if mb >= 1.0 {
        format!("{mb:.0} MB")
    } else if n > 0 {
        format!("{} KB", n.div_ceil(1000))
    } else {
        "Nothing".to_string()
    }
}

async fn data_tab(app: &App) -> Markup {
    let keep = core_prefs::retention_days();
    let stats = app.core.store_stats().await.ok();
    let media = tokio::task::spawn_blocking(|| dir_bytes(&satori_core::config::media_cache_dir()))
        .await
        .unwrap_or(0);
    let tab = Tab::Data;
    html! {
        (group("List backup", "Your follows, mutes, bookmarks and relay list as signed events. Restoring publishes them again, as they were.", html! {
            div class="settings-row" {
                div { p { "Export" } p class="settings-hint" { "Saves a file with the newest of each list." } }
                a class="button" href="/settings/backup" download="satori-lists.json" { "Export" }
            }
            form class="settings-row" method="post" action="/settings/restore" enctype="multipart/form-data" {
                div { p { "Import and restore" } p class="settings-hint" { "Publishes the lists in a backup file again, replacing what's on your relays now." } }
                label class="visually-hidden" for="restore-file" { "Backup file" }
                input id="restore-file" type="file" name="file" accept="application/json,.json" required;
                button { "Restore" }
            }
        }))
        (group("Storage", "This server's store is a cache; the relays are the archive. Feed posts older than the window are removed here and come back from your relays when you scroll. Your zaps, messages and lists are never removed.", html! {
            form method="post" action="/settings/retention" class="settings-row" {
                input type="hidden" name="tab" value=(tab.key());
                fieldset class="theme-choice" {
                    legend { "Keep feed history" }
                    @for (label, days) in RETENTION_CHOICES {
                        @let v = days.map(|d| d.to_string()).unwrap_or_else(|| "forever".into());
                        label {
                            input type="radio" name="days" value=(v) checked[keep == days];
                            " " (label)
                        }
                    }
                }
                button { "Save" }
            }
            (info_row("Store", &match stats {
                Some((b, count)) => format!("{} · {count} events", bytes(b)),
                None => "Not open yet.".to_string(),
            }))
            form class="settings-row" method="post" action="/settings/media-cache" {
                div { p { "Media cache" } p class="settings-hint" { @if media == 0 { "No pictures kept yet." } @else { (bytes(media)) " of pictures kept so pages load faster." } } }
                input type="hidden" name="tab" value=(tab.key());
                button { "Clear" }
            }
            form class="settings-row" method="post" action="/settings/rebuild" {
                div { p { "Rebuild" } p class="settings-hint" { "Compacts the store's file the next time this server starts." } }
                input type="hidden" name="tab" value=(tab.key());
                button { "Rebuild on restart" }
            }
        }))
        (group("About", "Satori for the web, free software under the MIT license. It runs on satori-core, the engine Satori for desktop uses.", html! {
            (info_row("Version", env!("CARGO_PKG_VERSION")))
            div class="settings-row" {
                a href=(crate::pages::settings::SOURCE) target="_blank" rel="noopener noreferrer" { "Source code" }
            }
        }))
    }
}

/// GET /settings/backup: the lists as a JSON file.
pub async fn backup(State(app): State<Shared>) -> Response {
    let mut rx = app.core.export_lists();
    let got = tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(ev) = rx.recv().await {
            match ev {
                FeedEvent::BackupJson(json) => return Ok(json),
                FeedEvent::Failed(e) => return Err(e),
                _ => {}
            }
        }
        Err("No answer.".to_string())
    })
    .await;
    match got {
        Ok(Ok(json)) => {
            let mut res = json.into_response();
            let h = res.headers_mut();
            h.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            h.insert(
                header::CONTENT_DISPOSITION,
                HeaderValue::from_static("attachment; filename=\"satori-lists.json\""),
            );
            res
        }
        Ok(Err(e)) => {
            app.flash(Flash::Error(format!(
                "Couldn't export your lists. {}",
                sentence(&e)
            )));
            to(Tab::Data)
        }
        Err(_) => {
            app.flash(Flash::Error(
                "Couldn't export your lists. The relays didn't answer in time.".into(),
            ));
            to(Tab::Data)
        }
    }
}

/// The biggest backup file a restore reads.
const MAX_BACKUP: usize = 4 * 1024 * 1024;

/// POST /settings/restore: publish the lists in a backup file again.
pub async fn restore(State(app): State<Shared>, mut form: Multipart) -> Response {
    let mut json = None;
    while let Ok(Some(field)) = form.next_field().await {
        if field.name() == Some("file") {
            match field.bytes().await {
                Ok(b) if b.len() <= MAX_BACKUP => json = Some(b),
                _ => {
                    app.flash(Flash::Error("That file is too big to be a backup.".into()));
                    return to(Tab::Data);
                }
            }
        }
    }
    let Some(json) = json.and_then(|b: Bytes| String::from_utf8(b.to_vec()).ok()) else {
        app.flash(Flash::Error("Choose a backup file first.".into()));
        return to(Tab::Data);
    };
    let Ok(events) = serde_json::from_str::<Vec<Event>>(&json) else {
        app.flash(Flash::Error(
            "That isn't a Satori backup: it should be a list of signed events.".into(),
        ));
        return to(Tab::Data);
    };
    let Some(lists) = restorable(events, app.core.pubkey()) else {
        app.flash(Flash::Error(
            "That backup has none of your lists in it, so nothing was restored.".into(),
        ));
        return to(Tab::Data);
    };
    let rx = app.core.import_lists(lists);
    let render: signer::Render = Box::new(move |app, outcome| {
        settle(
            app,
            outcome,
            "Your lists are restored.",
            "restore your lists",
        );
        to(Tab::Data)
    });
    signer::publish(&app, rx, render).await
}

/// The kinds a list backup holds: follows, mutes, relays and bookmarks,
/// as the export writes them.
const LIST_KINDS: [u16; 4] = [3, 10000, 10002, 10003];

/// What a restore may sign again: your own lists, signed by you. Restoring
/// re-signs each event, so a file that merely claims your key, or holds a
/// profile or a deletion, must not get through. None when nothing's left.
fn restorable(events: Vec<Event>, me: Option<PublicKey>) -> Option<String> {
    let me = me?;
    let kept: Vec<Event> = events
        .into_iter()
        .filter(|e| e.pubkey == me && LIST_KINDS.contains(&e.kind.as_u16()) && e.verify().is_ok())
        .collect();
    if kept.is_empty() {
        return None;
    }
    serde_json::to_string(&kept).ok()
}

#[derive(Deserialize)]
pub struct RetentionForm {
    days: String,
    tab: Option<String>,
}

/// POST /settings/retention: the feed history window.
pub async fn set_retention(State(app): State<Shared>, Form(f): Form<RetentionForm>) -> Response {
    let tab = tab_of(f.tab.as_deref());
    let value = if f.days == "forever" {
        serde_json::Value::String("forever".into())
    } else {
        match f.days.parse::<u64>() {
            Ok(d) if RETENTION_CHOICES.iter().any(|(_, c)| *c == Some(d)) => d.into(),
            _ => {
                app.flash(Flash::Error("That isn't one of the choices.".into()));
                return to(tab);
            }
        }
    };
    match core_prefs::set(&app.core, "retention_days", value) {
        Ok(()) => app.flash(Flash::Ok("Feed history window saved.".into())),
        Err(e) => app.flash(Flash::Error(format!(
            "Couldn't save that. {}",
            sentence(&e.to_string())
        ))),
    }
    to(tab)
}

#[derive(Deserialize)]
pub struct TabForm {
    tab: Option<String>,
}

/// POST /settings/media-cache: empty the picture cache.
pub async fn clear_media(State(app): State<Shared>, Form(f): Form<TabForm>) -> Response {
    let dir = satori_core::config::media_cache_dir();
    let cleared = tokio::task::spawn_blocking(move || match std::fs::remove_dir_all(&dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    })
    .await;
    match cleared {
        Ok(Ok(())) => app.flash(Flash::Ok("Media cache cleared.".into())),
        _ => app.flash(Flash::Error("Couldn't clear the media cache.".into())),
    }
    to(tab_of(f.tab.as_deref()))
}

/// POST /settings/rebuild: compact the store at the next start.
pub async fn rebuild(State(app): State<Shared>, Form(f): Form<TabForm>) -> Response {
    match satori_core::store::schedule_rebuild() {
        Ok(()) => app.flash(Flash::Ok(
            "The store will be compacted the next time this server starts.".into(),
        )),
        Err(e) => app.flash(Flash::Error(format!(
            "Couldn't schedule that. {}",
            sentence(&e)
        ))),
    }
    to(tab_of(f.tab.as_deref()))
}

/// Say how a publish went, as Settings' other saves do.
fn settle(app: &App, outcome: Outcome, done: &str, what: &str) {
    match outcome {
        Outcome::Done => app.flash(Flash::Ok(done.into())),
        Outcome::Failed(e) => app.flash(Flash::Error(format!("Couldn't {what}. {}", sentence(&e)))),
        Outcome::Slow => app.flash(Flash::Ok(
            "Still saving. Your signer or the relays are slow; it finishes in the background."
                .into(),
        )),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::Tab;

    #[test]
    fn the_tabs_keep_the_shared_order() {
        let names: Vec<&str> = Tab::ALL.iter().map(|t| t.name()).collect();
        assert_eq!(
            names,
            [
                "Feed",
                "Posting",
                "Relays",
                "Wallet",
                "Appearance",
                "Privacy",
                "Data"
            ]
        );
        for t in Tab::ALL {
            assert_eq!(Tab::parse(t.key()), Some(t));
        }
        assert_eq!(Tab::parse("account"), None);
    }

    #[test]
    fn a_restore_signs_again_only_your_own_signed_lists() {
        use nostr::prelude::*;
        let me = Keys::generate();
        let other = Keys::generate();
        let list = me
            .sign_event(UnsignedEvent::new(
                me.public_key(),
                Timestamp::now(),
                Kind::ContactList,
                Vec::<Tag>::new(),
                "",
            ))
            .unwrap();
        let profile = me
            .sign_event(UnsignedEvent::new(
                me.public_key(),
                Timestamp::now(),
                Kind::Metadata,
                Vec::<Tag>::new(),
                "{}",
            ))
            .unwrap();
        let theirs = other
            .sign_event(UnsignedEvent::new(
                other.public_key(),
                Timestamp::now(),
                Kind::MuteList,
                Vec::<Tag>::new(),
                "",
            ))
            .unwrap();
        // A list that claims my key but isn't signed by it.
        let mut forged: serde_json::Value = serde_json::to_value(&theirs).unwrap();
        forged["pubkey"] = me.public_key().to_hex().into();
        let forged: Event = serde_json::from_value(forged).unwrap();
        let kept = super::restorable(
            vec![list.clone(), profile, theirs, forged],
            Some(me.public_key()),
        )
        .unwrap();
        let kept: Vec<Event> = serde_json::from_str(&kept).unwrap();
        assert_eq!(kept, vec![list]);
        assert_eq!(super::restorable(Vec::new(), Some(me.public_key())), None);
    }

    #[test]
    fn sizes_read_as_people_say_them() {
        assert_eq!(super::bytes(12_400_000), "12 MB");
        assert_eq!(super::bytes(2_300_000_000), "2.3 GB");
        assert_eq!(super::bytes(48_200), "49 KB");
        assert_eq!(super::bytes(0), "Nothing");
    }
}
