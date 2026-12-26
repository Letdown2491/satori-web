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
use axum::response::Response;
use satori_core::manager::MuteRule;
use satori_core::privacy::PrivacyMode;
use serde::{Deserialize, Serialize};

use crate::auth::{data_file, write_private};
use crate::pages::settings_tabs::{Tab, to};
use crate::signer::{self, Outcome};
use crate::state::{App, Flash, Shared};

const PREFS_FILE: &str = "web-prefs.json";
pub const SOURCE: &str = "https://github.com/Letdown2491/satori-web";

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
/// message (desktop's `zap_presets`). In sats, or grains for Scruple.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ZapPreset {
    #[serde(rename = "sats")]
    pub amount: u64,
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
    /// The same, for zaps in Scruple, in grains.
    #[serde(default)]
    pub zap_grain_presets: Vec<ZapPreset>,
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
    /// Settings, Appearance: text size, as a percentage (#32).
    #[serde(default = "full_size")]
    pub text_scale: u32,
    /// Home shows columns on wide screens (#33).
    #[serde(default)]
    pub columns_on: bool,
    /// The columns, as their feeds' query strings, left to right.
    #[serde(default)]
    pub columns: Vec<String>,
}

fn full_size() -> u32 {
    100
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
            zap_grain_presets: Vec::new(),
            zap_instant: on(),
            zap_instant_sats: instant_sats(),
            attestr_relay: false,
            text_scale: full_size(),
            columns_on: false,
            columns: Vec::new(),
        }
    }
}

impl Prefs {
    /// The pills: the saved ones, or desktop's built-ins.
    pub fn presets(&self) -> Vec<ZapPreset> {
        saved_or(&self.zap_presets, &[21, 100, 500, 1000, 2100, 5000])
    }

    /// The pills for zaps in Scruple.
    pub fn grain_presets(&self) -> Vec<ZapPreset> {
        saved_or(
            &self.zap_grain_presets,
            &[1_000, 10_000, 100_000, 1_000_000],
        )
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

fn saved_or(saved: &[ZapPreset], built_in: &[u64]) -> Vec<ZapPreset> {
    if !saved.is_empty() {
        return saved.iter().take(PRESET_CAP).cloned().collect();
    }
    built_in
        .iter()
        .map(|&amount| ZapPreset {
            amount,
            message: String::new(),
        })
        .collect()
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
/// The text size for the page's `data-scale`, when it isn't 100%.
pub fn scale_attr() -> Option<String> {
    let s = prefs().text_scale;
    (s != 100).then(|| s.to_string())
}

pub fn theme() -> Theme {
    prefs().theme
}

fn save_theme(t: Theme) -> std::io::Result<()> {
    update_prefs(|p| p.theme = t)
}

/// Back to Settings, with the notice saying what happened.
fn back(app: &App, outcome: Outcome, done: String, what: &str, tab: Tab) -> Response {
    match outcome {
        Outcome::Done => app.flash(Flash::Ok(done)),
        Outcome::Unsure(why) => app.flash(Flash::Error(why)),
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
    to(tab)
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
            return to(Tab::Feed);
        }
    };
    let value = f.value.trim().trim_start_matches('#').to_string();
    if value.is_empty() {
        app.flash(Flash::Error("Write what to mute first.".into()));
        return to(Tab::Feed);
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
    let render: signer::Render =
        Box::new(move |app, outcome| back(app, outcome, done, &what, Tab::Feed));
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
    let render: signer::Render = Box::new(move |app, outcome| {
        back(app, outcome, done, "save your message relays", Tab::Relays)
    });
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
                return to(Tab::Relays);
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
    to(Tab::Relays)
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
            return to(Tab::Posting);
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
    let render: signer::Render = Box::new(move |app, outcome| {
        back(app, outcome, done, "save your media servers", Tab::Posting)
    });
    signer::publish(&app, rx, render).await
}

/// The three modes, as 0.7 explained them.
pub const PRIVACY_MODES: [(PrivacyMode, &str, &str); 3] = [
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

pub fn mode_name(mode: PrivacyMode) -> &'static str {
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
    to(Tab::Privacy)
}

#[derive(Deserialize)]
pub struct ThemeForm {
    theme: Theme,
}

pub async fn set_theme(
    State(app): State<Shared>,
    headers: axum::http::HeaderMap,
    Form(f): Form<ThemeForm>,
) -> Response {
    match save_theme(f.theme) {
        Ok(()) => app.flash(Flash::Ok("Theme saved.".into())),
        Err(e) => app.flash(Flash::Error(format!(
            "Couldn't save the theme. {}",
            sentence(&e.to_string())
        ))),
    }
    crate::pages::settings_tabs::reload(&headers, Tab::Appearance)
}

#[derive(Deserialize)]
pub struct NewPostsForm {
    /// The button shows after the change.
    on: bool,
}

#[derive(Deserialize)]
pub struct AttestrForm {
    on: bool,
}

/// Settings, Feed, Trust: Attestr's relay for attestations (#40).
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
    to(Tab::Feed)
}

/// Settings, Feed: "Hide the new posts button". Showing it again also
/// undoes "Hide until Satori restarts".
pub async fn set_new_posts(State(app): State<Shared>, Form(f): Form<NewPostsForm>) -> Response {
    match update_prefs(|p| p.new_posts_hidden = !f.on) {
        Ok(()) => {
            if !!f.on {
                app.new_posts_paused
                    .store(false, std::sync::atomic::Ordering::Relaxed);
            }
            app.flash(Flash::Ok(
                if !f.on {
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
    to(Tab::Feed)
}
