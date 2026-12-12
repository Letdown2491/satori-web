//! The zap sheet (#37), desktop's `views/zap.rs`: the bolt's deliberate
//! path. The amount is the big field, seeded with the instant amount;
//! the preset and recent pills seed it rather than send (a preset's
//! message fills only an empty message field). Then a message, the
//! anonymous switch, Zap, and the author's other ways to pay, which are
//! the answer when no wallet is connected (desktop's no-dead-end rule).
//!
//! It's a page, so it works without JavaScript: a pill submits the form
//! back to the sheet with its amount, keeping what you typed.

use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Redirect, Response};
use maud::html;
use nostr::prelude::*;
use serde::Deserialize;

use crate::form::Form;
use crate::pages::actions::{self, Mine};
use crate::pages::post::note_id;
use crate::pages::settings::{self, PRESET_CAP, ZapPreset};
use crate::render;
use crate::shell::{self, Nav};
use crate::signer::Outcome;
use crate::state::{App, Flash, Shared};

/// The most a zap can send, as desktop's field allows.
const MAX_SATS: u64 = 100_000_000;
/// How many recent amounts the sheet offers.
const RECENT: usize = 3;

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

#[derive(Deserialize, Default)]
pub struct SheetQuery {
    #[serde(default)]
    sats: Option<String>,
    #[serde(default)]
    message: String,
    #[serde(default)]
    anon: Option<String>,
    /// A pill's amount, which replaces the field's.
    #[serde(default)]
    pick: Option<u64>,
}

/// What the sheet shows in its fields.
struct Seed {
    sats: String,
    message: String,
    anon: bool,
}

/// GET /e/{id}/zap: the sheet.
pub async fn page(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<SheetQuery>,
) -> Response {
    let Some(ev) = actions::find(&app, &id).await else {
        return actions::gone();
    };
    let prefs = settings::prefs();
    let mut seed = Seed {
        sats: q
            .sats
            .clone()
            .unwrap_or_else(|| prefs.instant_sats().to_string()),
        message: q.message.clone(),
        anon: q.anon.is_some(),
    };
    if let Some(pick) = q.pick {
        seed.sats = pick.to_string();
        if seed.message.trim().is_empty()
            && let Some(p) = prefs.presets().into_iter().find(|p| p.sats == pick)
        {
            seed.message = p.message;
        }
    }
    sheet(&app, &ev, &seed, None, None).await
}

/// The sheet again after a Zap it couldn't send, with why.
pub async fn again(
    app: &App,
    ev: &Event,
    sats: Option<&str>,
    message: &str,
    anon: bool,
    problem: &str,
) -> Response {
    let seed = Seed {
        sats: sats.unwrap_or_default().to_string(),
        message: message.to_string(),
        anon,
    };
    sheet(app, ev, &seed, Some(problem), None).await
}

/// After the wallet answers: back to the post, saying how it went.
pub fn done(app: &App, ev: &Event, outcome: Outcome) -> Response {
    let url = format!("/e/{}", note_id(&ev.id));
    app.flash(match outcome {
        Outcome::Failed(e) => Flash::Error(format!("The zap didn't go through. {e}")),
        _ => Flash::Ok("Zapped.".into()),
    });
    shell::whole_page(Redirect::to(&url).into_response(), &url)
}

async fn sheet(
    app: &App,
    ev: &Event,
    seed: &Seed,
    problem: Option<&str>,
    note: Option<&str>,
) -> Response {
    let note_hex = note_id(&ev.id);
    let base = format!("/e/{note_hex}/zap");
    let profile = app.core.profile_of(&ev.pubkey);
    let who = match profile.as_ref() {
        Some(p) if !p.name.is_empty() => p.name.clone(),
        _ => render::short_key(&ev.pubkey),
    };
    let prefs = settings::prefs();
    let presets = prefs.presets();
    let recent: Vec<u64> = satori_core::wallet::ledger_recent_amounts(RECENT)
        .into_iter()
        .filter(|r| !presets.iter().any(|p| p.sats == *r))
        .collect();
    let wallet = Mine::now(app).wallet;
    let targets = crate::pages::profile::payment_targets_now(app, ev.pubkey).await;
    let others = crate::payto::others(&targets, profile.as_ref().map(|p| p.lud.as_str()));
    let pill = |sats: u64| {
        html! {
            button type="submit" class="pill" formaction=(base) formmethod="get" name="pick" value=(sats)
                aria-pressed=(if seed.sats == sats.to_string() { "true" } else { "false" }) {
                (sats) " sats"
            }
        }
    };
    let body = html! {
        div class="zap-sheet" {
            p class="zap-note" {
                @if seed.anon {
                    "The request is signed with a throwaway key, so the receipt shows no name."
                } @else {
                    "A public zap (NIP-57) through your wallet. The receipt shows your name."
                }
            }
            form id="zap-form" method="post" action=(base) {
                // The default button, so Enter in the amount zaps rather
                // than pressing the first pill.
                button type="submit" class="visually-hidden" tabindex="-1" aria-hidden="true" { "Zap" }
                input type="hidden" name="from" value="sheet";
                input type="hidden" name="note" value=(note_hex);
                div class="zap-hero" {
                    label for="zap-sats" class="visually-hidden" { "Amount, in sats" }
                    input id="zap-sats" type="text" name="sats" inputmode="numeric" autocomplete="off" required
                        value=(seed.sats) autofocus aria-describedby=[problem.map(|_| "zap-problem")];
                    span aria-hidden="true" { "sats" }
                }
                div class="pills" role="group" aria-label="Presets" {
                    @for p in &presets { (pill(p.sats)) }
                }
                @if !recent.is_empty() {
                    div class="pills" role="group" aria-label="Recent amounts" {
                        span class="pills-label" { "Recent" }
                        @for r in &recent { (pill(*r)) }
                    }
                }
                label for="zap-message" class="visually-hidden" { "Message" }
                input id="zap-message" type="text" name="message" maxlength=(satori_core::wallet::MESSAGE_CAP)
                    placeholder="Say thanks (optional)" value=(seed.message) autocomplete="off";
                label class="check" {
                    input type="checkbox" name="anon" value="1" checked[seed.anon];
                    "Anonymous zap"
                }
                @if let Some(p) = problem { p id="zap-problem" class="inline-error" role="alert" { (p) } }
                @if let Some(n) = note { p class="settings-hint" role="status" { (n) } }
                div class="zap-buttons" {
                    button type="submit" class="quiet" formaction="/zap/presets" name="save" value="1" { "+ Save preset" }
                    @if wallet {
                        button type="submit" class="primary" { "Zap" }
                    } @else {
                        a class="button primary" href="/wallet" { "Connect a wallet" }
                    }
                }
            }
            details class="zap-edit" {
                summary { "Edit presets" }
                ul {
                    @for p in &presets {
                        li {
                            span { (p.sats) " sats" @if !p.message.is_empty() { span class="muted" { " · " (p.message) } } }
                            form method="post" action="/zap/presets" {
                                input type="hidden" name="note" value=(note_hex);
                                button type="submit" class="quiet" name="remove" value=(p.sats)
                                    aria-label={ "Remove " (p.sats) " sats" } { "Remove" }
                            }
                        }
                    }
                }
            }
            form class="zap-instant" method="post" action="/zap/instant" {
                input type="hidden" name="note" value=(note_hex);
                input type="hidden" name="on" value=(if prefs.zap_instant { "0" } else { "1" });
                button type="submit" class="switch" role="switch" aria-checked=(if prefs.zap_instant { "true" } else { "false" }) {
                    span { "Instant zap on tap" }
                }
                p class="settings-hint" {
                    @if prefs.zap_instant {
                        "A tap on the bolt sends " (prefs.instant_sats()) " sats at once. Zap an amount, in a post's menu, opens this sheet."
                    } @else {
                        "A tap on the bolt opens this sheet."
                    }
                }
            }
            @if let Some(o) = others {
                section class="zap-others" aria-labelledby="zap-others" {
                    h2 id="zap-others" class="settings-group" {
                        @if wallet { "Other ways to pay" } @else { "No wallet connected. Other ways to pay:" }
                    }
                    div class="pay" { (o) }
                    p class="settings-hint" { "Choose one for its QR code and address. No amount is attached, so your wallet asks for one." }
                }
            }
        }
    };
    let url = base.clone();
    shell::whole_page(
        shell::page(app, &format!("Zap {who}"), Nav::None, body),
        &url,
    )
}

#[derive(Deserialize, Default)]
pub struct PresetForm {
    #[serde(default)]
    note: String,
    #[serde(default)]
    sats: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    anon: Option<String>,
    /// Set by "+ Save preset".
    #[serde(default)]
    save: Option<String>,
    /// The amount of a preset to take away.
    #[serde(default)]
    remove: Option<u64>,
}

/// POST /zap/presets: save the sheet's amount and message as a preset,
/// or take one away. Back to the sheet.
pub async fn presets(State(app): State<Shared>, Form(f): Form<PresetForm>) -> Response {
    let Some(ev) = actions::find(&app, &f.note).await else {
        return actions::gone();
    };
    let message = f.message.trim().to_string();
    let seed = Seed {
        sats: f.sats.clone(),
        message: f.message.clone(),
        anon: f.anon.is_some(),
    };
    if let Some(sats) = f.remove {
        let mut kept = settings::prefs().presets();
        kept.retain(|p| p.sats != sats);
        let saved = settings::update_prefs(|p| p.zap_presets = kept);
        let note = match saved {
            Ok(()) => "Preset removed.",
            Err(_) => "Couldn't save the presets.",
        };
        return sheet(&app, &ev, &seed, None, Some(note)).await;
    }
    if f.save.is_none() {
        return sheet(&app, &ev, &seed, None, None).await;
    }
    let Some(sats) = amount(&f.sats) else {
        return sheet(
            &app,
            &ev,
            &seed,
            Some("How many sats? A whole number, up to 100,000,000."),
            None,
        )
        .await;
    };
    if message.chars().count() > satori_core::wallet::MESSAGE_CAP {
        let problem = format!(
            "A message can be up to {} characters.",
            satori_core::wallet::MESSAGE_CAP
        );
        return sheet(&app, &ev, &seed, Some(&problem), None).await;
    }
    let mut list = settings::prefs().presets();
    list.retain(|p| p.sats != sats);
    list.insert(0, ZapPreset { sats, message });
    list.truncate(PRESET_CAP);
    let note = match settings::update_prefs(|p| p.zap_presets = list) {
        Ok(()) => "Preset saved.",
        Err(_) => "Couldn't save the presets.",
    };
    sheet(&app, &ev, &seed, None, Some(note)).await
}

#[derive(Deserialize, Default)]
pub struct InstantForm {
    #[serde(default)]
    note: String,
    #[serde(default)]
    on: String,
}

/// POST /zap/instant: turn instant zap on or off. Back to the sheet.
pub async fn instant(State(app): State<Shared>, Form(f): Form<InstantForm>) -> Response {
    let Some(ev) = actions::find(&app, &f.note).await else {
        return actions::gone();
    };
    let on = f.on == "1";
    let note = match settings::update_prefs(|p| p.zap_instant = on) {
        Ok(()) if on => "Instant zap is on.",
        Ok(()) => "Instant zap is off.",
        Err(_) => "Couldn't save that.",
    };
    let seed = Seed {
        sats: settings::prefs().instant_sats().to_string(),
        message: String::new(),
        anon: false,
    };
    sheet(&app, &ev, &seed, None, Some(note)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_amount_is_whole_sats_in_range() {
        assert_eq!(amount("21"), Some(21));
        assert_eq!(amount("2,100"), Some(2100));
        assert_eq!(amount(" 1 000 "), Some(1000));
        assert_eq!(amount("0"), None);
        assert_eq!(amount("1.5"), None);
        assert_eq!(amount("abc"), None);
        assert_eq!(amount("100000001"), None);
    }
}
