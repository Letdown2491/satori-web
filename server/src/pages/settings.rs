//! Settings (#10), grouped as design.md names them: Account, Feed,
//! Relays, Wallet, Appearance, Privacy, About, leaving out the groups
//! that have nothing in them yet. 0.8.0 has Account, Feed, Appearance and
//! About; 0.9.0 adds Relays (message relays first), Privacy and Wallet
//! (the same section as the Wallet page).
//!
//! Each change is a plain form that comes back to this page with a
//! notice saying what happened.

use crate::render::sentence;
use std::sync::RwLock;

use crate::form::Form;
use axum::extract::State;
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::manager::MuteRule;
use satori_core::privacy::PrivacyMode;
use serde::{Deserialize, Serialize};

use crate::auth::{data_file, write_private};
use crate::render;
use crate::shell::{self, Nav};
use crate::signer::{self, Outcome};
use crate::state::{App, Flash, Shared};

const PREFS_FILE: &str = "web-prefs.json";
const SOURCE: &str = "https://github.com/Letdown2491/satori-web";

/// Light, dark, or whatever the device prefers. It's the server's
/// setting, so it follows you to every browser you sign in from.
#[derive(Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    /// The page's `data-theme`; none follows the device.
    pub fn attr(self) -> Option<&'static str> {
        match self {
            Theme::System => None,
            Theme::Light => Some("light"),
            Theme::Dark => Some("dark"),
        }
    }
}

/// A zap amount kept as a pill on the zap sheet, with an optional
/// message (desktop's `zap_presets`).
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ZapPreset {
    pub sats: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
}

/// The most presets kept, as desktop: a row, not a list.
pub const PRESET_CAP: usize = 8;

/// The web app's own settings, in the data folder. They're the server's,
/// so they follow you to every browser you sign in from.
#[derive(Clone, Serialize, Deserialize)]
pub struct Prefs {
    #[serde(default)]
    pub theme: Theme,
    /// Settings, Feed: "Hide the new posts button" (design.md, New posts).
    #[serde(default)]
    pub new_posts_hidden: bool,
    /// Home's recent sources, newest first, as their query strings
    /// (`tag=nostr`, `relay=wss://…`).
    #[serde(default)]
    pub recent_sources: Vec<String>,
    /// The zap sheet's pills; empty means the built-ins.
    #[serde(default)]
    pub zap_presets: Vec<ZapPreset>,
    /// A tap on the bolt zaps at once (desktop's default); off, it opens
    /// the zap sheet.
    #[serde(default = "on")]
    pub zap_instant: bool,
    /// What that tap sends, in sats.
    #[serde(default = "instant_sats")]
    pub zap_instant_sats: u64,
    /// Also read attestations from, and publish vouches to, Attestr's
    /// relay (#40). Off unless turned on: it's a relay you didn't choose.
    #[serde(default)]
    pub attestr_relay: bool,
}

fn on() -> bool {
    true
}

fn instant_sats() -> u64 {
    21
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            theme: Theme::default(),
            new_posts_hidden: false,
            recent_sources: Vec::new(),
            zap_presets: Vec::new(),
            zap_instant: on(),
            zap_instant_sats: instant_sats(),
            attestr_relay: false,
        }
    }
}

impl Prefs {
    /// The pills: the saved ones, or desktop's built-ins.
    pub fn presets(&self) -> Vec<ZapPreset> {
        if self.zap_presets.is_empty() {
            [21, 100, 500, 1000, 2100, 5000]
                .into_iter()
                .map(|sats| ZapPreset {
                    sats,
                    message: String::new(),
                })
                .collect()
        } else {
            self.zap_presets.iter().take(PRESET_CAP).cloned().collect()
        }
    }

    /// What a tap on the bolt sends, kept in desktop's range.
    pub fn instant_sats(&self) -> u64 {
        if (1..=100_000).contains(&self.zap_instant_sats) {
            self.zap_instant_sats
        } else {
            instant_sats()
        }
    }
}

static PREFS: RwLock<Option<Prefs>> = RwLock::new(None);

/// The settings, read from the data folder once.
pub fn prefs() -> Prefs {
    if let Some(p) = PREFS.read().unwrap().as_ref() {
        return p.clone();
    }
    let p: Prefs = std::fs::read_to_string(data_file(PREFS_FILE))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    *PREFS.write().unwrap() = Some(p.clone());
    p
}

/// Change the settings and save them.
pub fn update_prefs(change: impl FnOnce(&mut Prefs)) -> std::io::Result<()> {
    let mut p = prefs();
    change(&mut p);
    write_private(&data_file(PREFS_FILE), &serde_json::to_string(&p).unwrap())?;
    *PREFS.write().unwrap() = Some(p);
    Ok(())
}

/// The theme every page draws with.
pub fn theme() -> Theme {
    prefs().theme
}

fn save_theme(t: Theme) -> std::io::Result<()> {
    update_prefs(|p| p.theme = t)
}

pub async fn page(State(app): State<Shared>) -> Response {
    let me = app.core.pubkey();
    let profile = me.and_then(|pk| app.core.profile_of(&pk));
    let mut muted = app.core.mutes();
    // Names from the cache; any it lacks are fetched for next time.
    let _ = app.core.ensure_profiles(muted.clone());
    let profiles: std::collections::HashMap<PublicKey, satori_core::manager::Profile> = muted
        .iter()
        .filter_map(|pk| app.core.profile_of(pk).map(|p| (*pk, p)))
        .collect();
    muted.sort_by_key(|pk| render::name(pk, &profiles).to_lowercase());
    let words = satori_core::filter::words();
    let hashtags = satori_core::filter::hashtags();
    let theme = theme();
    let privacy = satori_core::privacy::privacy_mode();
    let dm_relays = {
        let mut rx = app.core.dm_relays();
        tokio::time::timeout(std::time::Duration::from_secs(3), rx.recv())
            .await
            .ok()
            .flatten()
            .unwrap_or_default()
    };
    let (search_notes, search_people) = satori_core::manager::Core::search_relays();
    // An empty list means uploads go to the core's default server.
    let media_servers = {
        let mut rx = app.core.fetch_media_servers();
        let wait = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while let Some(ev) = rx.recv().await {
                if let satori_core::manager::FeedEvent::MediaServers(list) = ev {
                    return list;
                }
            }
            Vec::new()
        });
        wait.await.unwrap_or_default()
    };
    let body = html! {
        div class="settings" {
            section aria-labelledby="s-account" {
                h2 id="s-account" class="settings-group" { "Account" }
                @if let Some(pk) = me {
                    div class="settings-row who" {
                        a href={ "/p/" (render::npub(&pk)) } aria-hidden="true" tabindex="-1" {
                            (render::avatar(Some(&pk), profile.as_ref(), ""))
                        }
                        div {
                            p class="settings-name" { a href={ "/p/" (render::npub(&pk)) } { (profile.as_ref().map(|p| p.display()).filter(|n| !n.is_empty()).unwrap_or_else(|| render::short_key(&pk))) } }
                            p class="settings-key" { code { (render::npub(&pk)) } }
                        }
                    }
                }
                div class="settings-row" {
                    div {
                        p { "Signer" }
                        p class="settings-hint" {
                            @if app.signer.in_browser() { "Your browser extension signs for you." }
                            @else { "Your signer app signs for you, through a bunker link." }
                        }
                    }
                }
                div class="settings-row" {
                    p { "Sign out of Satori on every browser." }
                    form method="post" action="/logout" { button { "Sign out" } }
                }
            }

            section aria-labelledby="s-feed" {
                h2 id="s-feed" class="settings-group" { "Feed" }
                h3 class="settings-label" { "Muted accounts" }
                @if muted.is_empty() {
                    p class="settings-hint pad" { "None yet. Mute someone from the ⋮ menu on their profile." }
                }
                @for pk in &muted {
                    div class="settings-row" {
                        a href={ "/p/" (render::npub(pk)) } { (render::name(pk, &profiles)) }
                        form method="post" action="/settings/unmute" {
                            input type="hidden" name="who" value=(pk.to_hex());
                            button class="quiet" { "Unmute" }
                        }
                    }
                }
                (rules("Muted words", "word", &words, "A word or phrase"))
                (rules("Muted hashtags", "hashtag", &hashtags, "#hashtag"))
                h3 class="settings-label" { "Home" }
                @let paused = app.new_posts_paused.load(std::sync::atomic::Ordering::Relaxed);
                @let hidden = prefs().new_posts_hidden;
                div class="settings-row" {
                    p {
                        "New posts button"
                        span class="settings-hint" {
                            @if hidden { " · hidden" }
                            @else if paused { " · hidden until Satori restarts" }
                            @else { " · shown at the top of Home when posts arrive" }
                        }
                    }
                    form method="post" action="/settings/new-posts" {
                        input type="hidden" name="hidden" value=(if hidden || paused { "false" } else { "true" });
                        button class="quiet" { @if hidden || paused { "Show" } @else { "Hide" } }
                    }
                }
            }

            section aria-labelledby="s-relays" {
                h2 id="s-relays" class="settings-group" { "Relays" }
                h3 class="settings-label" { "Message relays" }
                p class="settings-hint pad" {
                    "Where people send you direct messages. Without any, Satori uses your read relays, but other apps may not find you."
                }
                form class="settings-row stack" method="post" action="/settings/dm-relays" {
                    label for="dm-relays" class="visually-hidden" { "Message relays, one per line" }
                    textarea id="dm-relays" name="relays" rows="3" placeholder="wss://relay.example.com" { (dm_relays.join("\n")) }
                    button { "Save" }
                }
                h3 class="settings-label" { "Search relays" }
                p class="settings-hint pad" {
                    "Search asks these relays, which keep an index (NIP-50). Leave a list empty for Satori's choice."
                }
                form class="settings-row stack" method="post" action="/settings/search-relays" {
                    label for="search-notes" { "For posts" }
                    textarea id="search-notes" name="notes" rows="3" placeholder="wss://search.example.com" { (search_notes.join("\n")) }
                    label for="search-people" { "For people" }
                    textarea id="search-people" name="people" rows="3" placeholder="wss://search.example.com" { (search_people.join("\n")) }
                    button { "Save" }
                }
                h3 class="settings-label" { "Media servers" }
                p class="settings-hint pad" {
                    "Where your pictures and videos are stored (Blossom). Each upload goes to all of them, so a picture outlives any one server. Without any, Satori uses " (satori_core::upload::DEFAULT_BLOSSOM_SERVER.trim_start_matches("https://")) "."
                }
                form class="settings-row stack" method="post" action="/settings/media-servers" {
                    label for="media-servers" class="visually-hidden" { "Media servers, one per line" }
                    textarea id="media-servers" name="servers" rows="3" placeholder="https://blossom.example.com" { (media_servers.join("\n")) }
                    button { "Save" }
                }
            }

            section aria-labelledby="s-wallet" {
                h2 id="s-wallet" class="settings-group" { "Wallet" }
                (crate::pages::wallet::section(&app, crate::pages::wallet::From::Settings))
            }

            section aria-labelledby="s-appearance" {
                h2 id="s-appearance" class="settings-group" { "Appearance" }
                form method="post" action="/settings/theme" class="settings-row" {
                    fieldset class="theme-choice" {
                        legend { "Theme" }
                        @for (value, label) in [(Theme::System, "Match my device"), (Theme::Light, "Light"), (Theme::Dark, "Dark")] {
                            @let v = serde_json::to_value(value).unwrap();
                            label {
                                input type="radio" name="theme" value=(v.as_str().unwrap_or_default()) checked[theme == value];
                                " " (label)
                            }
                        }
                    }
                    button { "Save" }
                }
            }

            section aria-labelledby="s-privacy" {
                h2 id="s-privacy" class="settings-group" { "Privacy" }
                form method="post" action="/settings/privacy" class="settings-row" {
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
                @let attestr = prefs().attestr_relay;
                div class="settings-row" {
                    p {
                        "Attestr's relay for attestations"
                        span class="settings-hint" {
                            @if attestr { " · on. Profiles also look for attestations on relay.attestr.xyz, and your vouches go there too." }
                            @else { " · off. Turned on, profiles also look for attestations on relay.attestr.xyz, which collects them from public relays, and your vouches go there too. It's a relay you didn't choose: each profile you open tells it whose attestations you're looking at." }
                        }
                    }
                    form method="post" action="/settings/attestr-relay" {
                        input type="hidden" name="on" value=(if attestr { "false" } else { "true" });
                        button class="quiet" { @if attestr { "Turn off" } @else { "Turn on" } }
                    }
                }
                p class="settings-hint pad" {
                    @if satori_core::tor::available() {
                        "Tor is set up. Relays and servers on .onion addresses always go through it."
                    } @else {
                        "Tor isn't set up on this server (TOR_SOCKS), so Balanced and Strict have no effect yet, and .onion relays can't be reached."
                    }
                }
            }

            section aria-labelledby="s-about" {
                h2 id="s-about" class="settings-group" { "About" }
                div class="settings-row" {
                    div {
                        p { "Satori for the web " (env!("CARGO_PKG_VERSION")) }
                        p class="settings-hint" { "Free software under the MIT license. It runs on satori-core, the engine Satori for desktop uses." }
                    }
                }
                div class="settings-row" {
                    a href=(SOURCE) target="_blank" rel="noopener noreferrer" { "Source code" }
                }
            }
        }
    };
    shell::page(&app, "Settings", Nav::None, body)
}

fn rules(title: &str, rule: &str, values: &[String], placeholder: &str) -> Markup {
    html! {
        h3 class="settings-label" { (title) }
        @for v in values {
            div class="settings-row" {
                span { @if rule == "hashtag" { "#" } (v) }
                form method="post" action="/settings/mute-rule" {
                    input type="hidden" name="rule" value=(rule);
                    input type="hidden" name="value" value=(v);
                    input type="hidden" name="add" value="false";
                    button class="quiet" aria-label={ "Remove " (v) } { "Remove" }
                }
            }
        }
        form method="post" action="/settings/mute-rule" class="settings-row add-rule" {
            input type="hidden" name="rule" value=(rule);
            input type="hidden" name="add" value="true";
            label class="visually-hidden" for={ "add-" (rule) } { "Add to " (title.to_lowercase()) }
            input id={ "add-" (rule) } type="text" name="value" required placeholder=(placeholder) autocomplete="off";
            button { "Add" }
        }
    }
}

/// Back to Settings, with the notice saying what happened.
fn back(app: &App, outcome: Outcome, done: String, what: &str) -> Response {
    match outcome {
        Outcome::Done => app.flash(Flash::Ok(done)),
        Outcome::Failed(e) => app.flash(Flash::Error(format!("Couldn't {what}. {}", sentence(&e)))),
        Outcome::Slow => app.flash(Flash::Ok(
            "Still saving. Your signer or the relays are slow; it finishes in the background."
                .into(),
        )),
        Outcome::Undone
        | Outcome::Held { .. }
        | Outcome::Scheduled { .. }
        | Outcome::Uploaded { .. } => {}
    }
    shell::whole_page(Redirect::to("/settings").into_response(), "/settings")
}

#[derive(Deserialize)]
pub struct UnmuteForm {
    who: String,
}

pub async fn unmute(State(app): State<Shared>, Form(f): Form<UnmuteForm>) -> Response {
    let Ok(pk) = PublicKey::parse(&f.who) else {
        app.flash(Flash::Error("That isn't an account.".into()));
        return shell::whole_page(Redirect::to("/settings").into_response(), "/settings");
    };
    let name = app
        .core
        .profile_of(&pk)
        .map(|p| p.display())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| render::short_key(&pk));
    let rx = app.core.set_muted(pk, false);
    let render: signer::Render = Box::new(move |app, outcome| {
        back(
            app,
            outcome,
            format!("You unmuted {name}."),
            &format!("unmute {name}"),
        )
    });
    signer::publish(&app, rx, render).await
}

#[derive(Deserialize)]
pub struct RuleForm {
    rule: String,
    value: String,
    add: bool,
}

pub async fn mute_rule(State(app): State<Shared>, Form(f): Form<RuleForm>) -> Response {
    let rule = match f.rule.as_str() {
        "word" => MuteRule::Word,
        "hashtag" => MuteRule::Hashtag,
        _ => {
            app.flash(Flash::Error("That isn't something Satori can mute.".into()));
            return shell::whole_page(Redirect::to("/settings").into_response(), "/settings");
        }
    };
    let value = f.value.trim().trim_start_matches('#').to_string();
    if value.is_empty() {
        app.flash(Flash::Error("Write what to mute first.".into()));
        return shell::whole_page(Redirect::to("/settings").into_response(), "/settings");
    }
    let shown = if f.rule == "hashtag" {
        format!("#{value}")
    } else {
        format!("\u{201c}{value}\u{201d}")
    };
    let (done, what) = if f.add {
        (format!("Muted {shown}."), format!("mute {shown}"))
    } else {
        (
            format!("{shown} is no longer muted."),
            format!("unmute {shown}"),
        )
    };
    let rx = app.core.set_mute_rule(rule, value, f.add);
    let render: signer::Render = Box::new(move |app, outcome| back(app, outcome, done, &what));
    signer::publish(&app, rx, render).await
}

#[derive(Deserialize)]
pub struct DmRelaysForm {
    relays: String,
}

/// Publish your message relays (kind 10050), one per line.
pub async fn dm_relays(State(app): State<Shared>, Form(f): Form<DmRelaysForm>) -> Response {
    let urls: Vec<String> = f
        .relays
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|u| !u.is_empty())
        .map(str::to_owned)
        .collect();
    let done = if urls.is_empty() {
        "Message relays cleared.".to_string()
    } else {
        "Message relays saved.".to_string()
    };
    let rx = app.core.set_dm_relays(urls);
    let render: signer::Render =
        Box::new(move |app, outcome| back(app, outcome, done, "save your message relays"));
    signer::publish(&app, rx, render).await
}

#[derive(Deserialize)]
pub struct SearchRelaysForm {
    #[serde(default)]
    notes: String,
    #[serde(default)]
    people: String,
}

/// Save the search relays (this server only). An empty list is Satori's
/// own choice.
pub async fn search_relays(State(app): State<Shared>, Form(f): Form<SearchRelaysForm>) -> Response {
    let mut lists: Vec<Vec<String>> = Vec::new();
    for text in [&f.notes, &f.people] {
        let mut list: Vec<String> = Vec::new();
        for word in text
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|w| !w.is_empty())
        {
            let Some(url) = crate::pages::relays::relay_url(word) else {
                app.flash(Flash::Error(format!("{word} isn't a relay address.")));
                return shell::whole_page(Redirect::to("/settings").into_response(), "/settings");
            };
            if !list.contains(&url) {
                list.push(url);
            }
        }
        lists.push(list);
    }
    let people = lists.pop().unwrap_or_default();
    let notes = lists.pop().unwrap_or_default();
    satori_core::manager::Core::set_search_relays(notes, people);
    app.flash(Flash::Ok("Search relays saved.".into()));
    shell::whole_page(Redirect::to("/settings").into_response(), "/settings")
}

#[derive(Deserialize)]
pub struct MediaServersForm {
    servers: String,
}

/// Publish your media servers (kind 10063), one per line. Each must be an
/// https address on the open internet, as the core will only upload there.
pub async fn media_servers(State(app): State<Shared>, Form(f): Form<MediaServersForm>) -> Response {
    let mut urls: Vec<String> = Vec::new();
    for word in f.servers.split(|c: char| c.is_whitespace() || c == ',') {
        if word.is_empty() {
            continue;
        }
        let url = if word.contains("://") {
            word.to_owned()
        } else {
            format!("https://{word}")
        };
        if !satori_core::media::is_safe_media_url(&url) {
            app.flash(Flash::Error(format!(
                "{word} can't be a media server. Use an https address on the open internet."
            )));
            return shell::whole_page(Redirect::to("/settings").into_response(), "/settings");
        }
        let url = url.trim_end_matches('/').to_owned();
        if !urls.contains(&url) {
            urls.push(url);
        }
    }
    let done = if urls.is_empty() {
        "Media servers cleared.".to_string()
    } else {
        "Media servers saved.".to_string()
    };
    let rx = app.core.set_media_servers(urls);
    let render: signer::Render =
        Box::new(move |app, outcome| back(app, outcome, done, "save your media servers"));
    signer::publish(&app, rx, render).await
}

/// The three modes, as 0.7 explained them.
const PRIVACY_MODES: [(PrivacyMode, &str, &str); 3] = [
    (PrivacyMode::Off, "Off", "Direct connections, the fastest."),
    (
        PrivacyMode::Balanced,
        "Balanced",
        "Relays and servers go through Tor, and connect directly when Tor is blocked, so nothing breaks, though that can reveal this server's address.",
    ),
    (
        PrivacyMode::Strict,
        "Strict",
        "Everything goes through Tor and never directly: the most private, but slower, and what blocks Tor won't load.",
    ),
];

fn mode_name(mode: PrivacyMode) -> &'static str {
    match mode {
        PrivacyMode::Off => "off",
        PrivacyMode::Balanced => "balanced",
        PrivacyMode::Strict => "strict",
    }
}

#[derive(Deserialize)]
pub struct PrivacyForm {
    mode: PrivacyMode,
}

/// Save the privacy mode. The relays reconnect the new way at once.
pub async fn set_privacy(State(app): State<Shared>, Form(f): Form<PrivacyForm>) -> Response {
    app.core.set_privacy_mode(f.mode);
    let label = PRIVACY_MODES
        .iter()
        .find(|(m, ..)| *m == f.mode)
        .map(|(_, l, _)| *l)
        .unwrap_or_default();
    app.flash(Flash::Ok(format!("Privacy set to {label}.")));
    shell::whole_page(Redirect::to("/settings").into_response(), "/settings")
}

#[derive(Deserialize)]
pub struct ThemeForm {
    theme: Theme,
}

pub async fn set_theme(State(app): State<Shared>, Form(f): Form<ThemeForm>) -> Response {
    match save_theme(f.theme) {
        Ok(()) => app.flash(Flash::Ok("Theme saved.".into())),
        Err(e) => app.flash(Flash::Error(format!(
            "Couldn't save the theme. {}",
            sentence(&e.to_string())
        ))),
    }
    shell::whole_page(Redirect::to("/settings").into_response(), "/settings")
}

#[derive(Deserialize)]
pub struct NewPostsForm {
    hidden: bool,
}

#[derive(Deserialize)]
pub struct AttestrForm {
    on: bool,
}

/// Settings, Privacy: Attestr's relay for attestations (#40).
pub async fn set_attestr_relay(State(app): State<Shared>, Form(f): Form<AttestrForm>) -> Response {
    match update_prefs(|p| p.attestr_relay = f.on) {
        Ok(()) => {
            satori_core::nip::attestation::set_use_attestr_relay(f.on);
            app.flash(Flash::Ok(
                if f.on {
                    "Satori now also uses Attestr's relay for attestations."
                } else {
                    "Satori no longer uses Attestr's relay."
                }
                .into(),
            ))
        }
        Err(e) => app.flash(Flash::Error(format!(
            "Couldn't save that. {}",
            sentence(&e.to_string())
        ))),
    }
    shell::whole_page(
        Redirect::to("/settings#s-privacy").into_response(),
        "/settings",
    )
}

/// Settings, Feed: "Hide the new posts button". Showing it again also
/// undoes "Hide until Satori restarts".
pub async fn set_new_posts(State(app): State<Shared>, Form(f): Form<NewPostsForm>) -> Response {
    match update_prefs(|p| p.new_posts_hidden = f.hidden) {
        Ok(()) => {
            if !f.hidden {
                app.new_posts_paused
                    .store(false, std::sync::atomic::Ordering::Relaxed);
            }
            app.flash(Flash::Ok(
                if f.hidden {
                    "The new posts button is hidden."
                } else {
                    "The new posts button shows again."
                }
                .into(),
            ))
        }
        Err(e) => app.flash(Flash::Error(format!(
            "Couldn't save that. {}",
            sentence(&e.to_string())
        ))),
    }
    shell::whole_page(
        Redirect::to("/settings#s-feed").into_response(),
        "/settings",
    )
}
