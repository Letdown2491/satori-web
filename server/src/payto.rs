//! How to pay someone (design.md, Payment targets; NIP-A3): the zap
//! address, the other targets in three columns, and the card each one
//! opens. The core parses the targets (`nip::payto`); this draws them as
//! desktop's views/payto.rs does.
//!
//! The cards are popovers, so they open and close without JavaScript.
//! Copying needs JavaScript; without it the address sits in the card,
//! ready to select.

use maud::{Markup, PreEscaped, html};
use satori_core::nip::payto::{self, Network, PaymentTarget};

use crate::shell::{self, Icon};

/// The marks desktop and Android draw (`static/payto`, see its README):
/// coins from spothq/cryptocurrency-icons (CC0), Scruple's own (MIT).
/// Each is one colour, so it takes the text's.
const MARKS: &[(&str, &str)] = &[
    ("bitcoin", include_str!("../static/payto/bitcoin.svg")),
    (
        "bitcoincash",
        include_str!("../static/payto/bitcoincash.svg"),
    ),
    ("dash", include_str!("../static/payto/dash.svg")),
    ("ethereum", include_str!("../static/payto/ethereum.svg")),
    ("litecoin", include_str!("../static/payto/litecoin.svg")),
    ("monero", include_str!("../static/payto/monero.svg")),
    ("nano", include_str!("../static/payto/nano.svg")),
    ("scruple", include_str!("../static/payto/scruple.svg")),
    ("solana", include_str!("../static/payto/solana.svg")),
    ("zcash", include_str!("../static/payto/zcash.svg")),
];

/// A target's mark: the zap bolt for Lightning, the Bitcoin mark for
/// silent payments and DNS addresses (both Bitcoin formats), the coin's
/// mark, or a two-letter lettermark for anything else, payment apps
/// included, since their logos are trademarks.
pub fn mark(target_type: &str) -> Markup {
    if target_type == "lightning" {
        return html! { span class="mark" aria-hidden="true" { (shell::icon(Icon::Zap)) } };
    }
    let name = match target_type {
        "bip352" | "bip353" => "bitcoin",
        t => t,
    };
    match MARKS.iter().find(|(m, _)| *m == name) {
        Some((_, svg)) => {
            let svg = svg
                .replacen("<svg ", r#"<svg class="mark" aria-hidden="true" "#, 1)
                .replace(r##"fill="#000""##, r#"fill="currentColor""#);
            PreEscaped(svg)
        }
        None => html! { span class="mark letters" aria-hidden="true" { (letters(target_type)) } },
    }
}

/// The initials of a two-word name ("Cash App" → "CA"), else the first
/// two letters ("Venmo" → "Ve").
fn letters(target_type: &str) -> String {
    let name = payto::display_name(target_type);
    let words: Vec<&str> = name.split([' ', '-']).filter(|w| !w.is_empty()).collect();
    if words.len() >= 2 {
        return words[..2]
            .iter()
            .filter_map(|w| w.chars().next())
            .flat_map(char::to_uppercase)
            .collect();
    }
    name.chars().take(2).collect()
}

/// Its name in the zap sheet, where "Scruple" alone could be taken for a
/// zap in Scruple.
pub fn name_in_sheet(t: &PaymentTarget) -> String {
    match t.target_type.as_str() {
        "scruple" => "Scruple on-chain".into(),
        other => payto::display_name(other).to_string(),
    }
}

/// "Testnet" or "Devnet": those coins aren't real.
pub fn network_label(t: &PaymentTarget) -> Option<&'static str> {
    match payto::network(t) {
        Network::Main => None,
        Network::Test => Some("Testnet"),
        Network::Dev => Some("Devnet"),
    }
}

/// A line that copies its text on click, with a page showing the text
/// as the fallback (`fallback`), as the post menu's copies do.
pub fn copy_line(text: &str, shown: &str, fallback: &str) -> Markup {
    html! {
        a class="copy-line" href=(fallback) h-copy=(text) data-copy="text" {
            span class="copy-text" { (shown) }
            span class="copy-hint" { " · click to copy" }
        }
    }
}

/// The profile's way-to-pay block: the zap address, Lightning targets
/// with another address, then the rest in three columns. `owner` is the
/// profile's npub, for the copy page.
pub fn block(targets: &[PaymentTarget], lud16: Option<&str>, owner: &str) -> Markup {
    let lud16 = lud16.map(str::trim).filter(|z| !z.is_empty());
    let others = others(targets, lud16);
    if lud16.is_none() && others.is_none() {
        return html! {};
    }
    html! {
        div class="pay" {
            @if let Some(z) = lud16 {
                p class="pay-row" {
                    (mark("lightning"))
                    span class="visually-hidden" { "Zap address: " }
                    (copy_line(z, z, &format!("/p/{owner}/copy/zap")))
                }
            }
            @if let Some(o) = others { (o) }
        }
    }
}

/// Their targets besides the zap address, each opening its card: a
/// Lightning target on a row of its own, the rest in a grid. None when
/// there are none (a Lightning target with the zap address is what a
/// zap already pays).
pub fn others(targets: &[PaymentTarget], lud16: Option<&str>) -> Option<Markup> {
    let lud16 = lud16.map(str::trim).filter(|z| !z.is_empty());
    let shown: Vec<(usize, &PaymentTarget)> = targets
        .iter()
        .take(payto::MAX_TARGETS)
        .enumerate()
        .filter(|(_, t)| !payto::duplicates_zap_address(t, lud16))
        .collect();
    if shown.is_empty() {
        return None;
    }
    let (rows, cells): (Vec<_>, Vec<_>) = shown
        .iter()
        .partition(|(_, t)| t.target_type == "lightning");
    Some(html! {
        @for (i, t) in &rows {
            p class="pay-row" {
                button type="button" class="pay-target" popovertarget=(card_id(*i)) {
                    (mark(&t.target_type))
                    span class="pay-name" { (payto::display_name(&t.target_type)) }
                    span class="pay-address" { (t.authority) }
                }
            }
        }
        @if !cells.is_empty() {
            ul class="pay-grid" aria-label="Other ways to pay" {
                @for (i, t) in &cells {
                    li {
                        button type="button" class="pay-target" popovertarget=(card_id(*i)) {
                            (mark(&t.target_type))
                            span class="pay-name" { (payto::display_name(&t.target_type)) }
                            @if let Some(net) = network_label(t) { span class="pay-net" { (net) } }
                        }
                    }
                }
            }
        }
        @for (i, t) in &shown { (card(*i, t)) }
    })
}

fn card_id(i: usize) -> String {
    format!("pay-{i}")
}

/// The card a target opens (satori-android's PaymentTargetSheet): the
/// mark, name and ticker, a QR code of the bare address on white, the
/// address, then Copy, Open in wallet and Close. No amount is ever
/// attached (D93).
fn card(i: usize, t: &PaymentTarget) -> Markup {
    let id = card_id(i);
    let title = format!("{id}-title");
    html! {
        div class="dialog pay-card" id=(id) popover role="dialog" aria-labelledby=(title) {
            h2 id=(title) {
                (mark(&t.target_type))
                (payto::display_name(&t.target_type))
                @if let Some(ticker) = payto::ticker(&t.target_type) { span class="ticker" { (ticker) } }
                @if let Some(net) = network_label(t) { span class="pay-net" { (net) } }
            }
            (card_body(t, html! {
                button type="button" popovertarget=(id) popovertargetaction="hide" { "Close" }
            }))
        }
    }
}

/// The QR code, the address and its buttons, with `close` as the last.
pub fn card_body(t: &PaymentTarget, close: Markup) -> Markup {
    html! {
        div class="qr" { (shell::qr_svg(&t.authority)) }
        p class="pay-full" { code { (t.authority) } }
        div class="dialog-buttons" {
            button type="button" class="needs-js" h-copy=(t.authority) data-copy="text" { "Copy" }
            a class="button" href=(payto::uri_for(t)) { "Open in wallet" }
            (close)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(t: &str, a: &str) -> PaymentTarget {
        PaymentTarget {
            target_type: t.into(),
            authority: a.into(),
        }
    }

    /// Marks take the text's colour; types without one get letters.
    #[test]
    fn marks_are_tinted_or_lettered() {
        let monero = mark("monero").into_string();
        assert!(monero.contains(r#"fill="currentColor""#) && !monero.contains("#000"));
        assert!(mark("bip352").into_string().contains("<svg"));
        assert!(mark("cashme").into_string().contains(">CA<"));
        assert!(mark("venmo").into_string().contains(">Ve<"));
    }

    /// The zap address shows once: a Lightning target with the same
    /// address is left out, one with another address stays.
    #[test]
    fn the_zap_address_shows_once() {
        let targets = vec![
            target("lightning", "me@example.com"),
            target("lightning", "other@example.com"),
            target("monero", "4abc"),
        ];
        let html = block(&targets, Some("me@example.com"), "npub1x").into_string();
        assert_eq!(
            html.matches("me@example.com").count(),
            2,
            "the zap row's text and its copy"
        );
        assert!(html.contains("other@example.com"));
        assert!(html.contains("Monero"));
        assert!(block(&[], None, "npub1x").into_string().is_empty());
    }
}
