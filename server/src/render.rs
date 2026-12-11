//! Shared pieces of pages: names, keys, ages, avatars, and the image route
//! every picture goes through.

use std::collections::HashMap;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::manager::Profile;
use serde::Deserialize;

use crate::state::Shared;

pub fn npub(pk: &PublicKey) -> String {
    pk.to_bech32().unwrap_or_else(|_| pk.to_hex())
}

/// "npub1abcd…wxyz", for someone without a name.
pub fn short_key(pk: &PublicKey) -> String {
    let n = npub(pk);
    format!(
        "{}…{}",
        &n[..10.min(n.len())],
        &n[n.len().saturating_sub(4)..]
    )
}

pub fn name(pk: &PublicKey, profiles: &HashMap<PublicKey, Profile>) -> String {
    profiles
        .get(pk)
        .map(|p| p.display())
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| short_key(pk))
}

/// A short age, as both apps show it: "now", "5m", "3h", "2d", then a date.
pub fn age(at: Timestamp) -> String {
    let secs = Timestamp::now().as_secs().saturating_sub(at.as_secs());
    match secs {
        0..60 => "now".into(),
        60..3_600 => format!("{}m", secs / 60),
        3_600..86_400 => format!("{}h", secs / 3_600),
        86_400..604_800 => format!("{}d", secs / 86_400),
        _ => date(at),
    }
}

/// "12 Mar 2026", in UTC (the server doesn't know the reader's zone).
pub fn date(at: Timestamp) -> String {
    let days = at.as_secs() / 86_400;
    let (y, m, d) = civil(days as i64);
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!("{d} {} {y}", MONTHS[(m - 1) as usize])
}

/// The full time under an opened post: "12 Mar 2026, 14:05 UTC".
pub fn full_time(at: Timestamp) -> String {
    let secs = at.as_secs();
    format!(
        "{}, {:02}:{:02} UTC",
        date(at),
        (secs % 86_400) / 3_600,
        (secs % 3_600) / 60
    )
}

/// Days since 1970 to a civil date (Howard Hinnant's algorithm).
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// The URL every picture loads from: this server fetches it, so the browser
/// never contacts the picture's host.
pub fn img_url(url: &str, thumb: bool) -> String {
    let mut q = String::from("/img?u=");
    for b in url.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                q.push(b as char)
            }
            _ => q.push_str(&format!("%{b:02X}")),
        }
    }
    if thumb {
        q.push_str("&t=1");
    }
    q
}

/// An avatar, or the first letter of the name when there's no picture.
pub fn avatar(pk: Option<&PublicKey>, profile: Option<&Profile>, size: &str) -> Markup {
    match profile
        .map(|p| p.picture.as_str())
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
    {
        Some(url) => {
            html! { img class={ "avatar " (size) } src=(img_url(url, true)) alt="" loading="lazy" decoding="async"; }
        }
        None => {
            // An empty circle until a name is known: a dot or a key's
            // first letter reads as a glitch.
            let _ = pk;
            let initial = profile
                .map(|p| p.display())
                .filter(|n| !n.is_empty() && !n.starts_with("npub1"))
                .and_then(|n| n.chars().next())
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_default();
            html! { span class={ "avatar ph " (size) } aria-hidden="true" { (initial) } }
        }
    }
}

#[derive(Deserialize)]
pub struct ImgQuery {
    u: String,
    t: Option<String>,
}

/// `/img?u=<url>`: the core fetches the picture (blocking private and
/// local addresses, caching on disk) and the browser gets the bytes. `t=1`
/// asks for the small rendition avatars use.
pub async fn img(State(app): State<Shared>, Query(q): Query<ImgQuery>) -> Response {
    let mut rx = app.core.fetch_image(q.u);
    let got = tokio::time::timeout(Duration::from_secs(15), rx.recv()).await;
    let Ok(Some(Ok(image))) = got else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let (bytes, mime) = match (q.t.is_some(), image.thumb) {
        (true, Some(thumb)) => (thumb, "image/png"),
        _ => {
            let mime = match image.format {
                image::ImageFormat::Png => "image/png",
                image::ImageFormat::Gif => "image/gif",
                image::ImageFormat::WebP => "image/webp",
                image::ImageFormat::Avif => "image/avif",
                _ => "image/jpeg",
            };
            (image.bytes, mime)
        }
    };
    let mut res = bytes.into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=86400"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    // An image is never a document: no scripts even if opened directly.
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    res
}

/// A post's words with links: web addresses become links (opened without
/// telling the site where they came from), `nostr:` mentions of people
/// become their names, and mentions of posts link to them.
pub fn content(text: &str, profiles: &HashMap<PublicKey, Profile>) -> Markup {
    let mut parts: Vec<Markup> = Vec::new();
    let mut plain = String::new();
    // Blank lines around a post would show as empty space.
    let mut rest = text.trim();
    while !rest.is_empty() {
        let next = ["https://", "http://", "nostr:"]
            .iter()
            .filter_map(|p| rest.find(p))
            .min();
        let Some(at) = next else {
            plain.push_str(rest);
            break;
        };
        // Only at the start of a word.
        if at > 0 && !rest[..at].ends_with(|c: char| c.is_whitespace() || c == '(') {
            let skip = at + rest[at..].find(':').map_or(1, |i| i + 1);
            plain.push_str(&rest[..skip]);
            rest = &rest[skip..];
            continue;
        }
        plain.push_str(&rest[..at]);
        let word_end = rest[at..]
            .find(char::is_whitespace)
            .map_or(rest.len(), |i| at + i);
        let mut word = &rest[at..word_end];
        // Punctuation after a link belongs to the sentence.
        while word.ends_with(['.', ',', '!', '?', ')', ';', ':', '"', '\'']) {
            word = &word[..word.len() - 1];
        }
        let consumed = at + word.len();
        let link = if let Some(id) = word.strip_prefix("nostr:") {
            mention(id, profiles)
        } else if word.len() > "https://".len() {
            Some(
                html! { a href=(word) target="_blank" rel="noopener noreferrer nofollow" { (shorten_url(word)) } },
            )
        } else {
            None
        };
        match link {
            Some(m) => {
                parts.push(html! { (plain) });
                plain.clear();
                parts.push(m);
            }
            None => plain.push_str(word),
        }
        rest = &rest[consumed..];
    }
    parts.push(html! { (plain) });
    html! { @for p in parts { (p) } }
}

fn mention(id: &str, profiles: &HashMap<PublicKey, Profile>) -> Option<Markup> {
    if let Ok(pk) = PublicKey::from_bech32(id) {
        return Some(
            html! { a class="mention" href={ "/p/" (npub(&pk)) } { "@" (name(&pk, profiles)) } },
        );
    }
    if let Ok(p) = Nip19Profile::from_bech32(id) {
        return Some(
            html! { a class="mention" href={ "/p/" (npub(&p.public_key)) } { "@" (name(&p.public_key, profiles)) } },
        );
    }
    if id.starts_with("note1") || id.starts_with("nevent1") {
        return Some(html! { a href={ "/e/" (id) } { "a post" } });
    }
    None
}

/// "example.com/a-long-pa…", as both apps show links.
fn shorten_url(url: &str) -> String {
    let bare = url
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_start_matches("www.");
    if bare.chars().count() > 40 {
        format!("{}…", bare.chars().take(38).collect::<String>())
    } else {
        bare.to_owned()
    }
}

/// The ensō, desktop's brush circle: a 320° arc tapering inward toward its
/// tail (crates/app-gpui/src/icons.rs, enso_glyph).
pub fn enso(size: u32) -> Markup {
    let mut d = String::new();
    let (start, sweep, n) = (60f32.to_radians(), 320f32.to_radians(), 80);
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let a = start + sweep * t;
        let r = 9.2 - 1.1 * t;
        let (x, y) = (12.0 + r * a.cos(), 12.0 + r * a.sin());
        d.push_str(&format!("{}{x:.2} {y:.2}", if i == 0 { "M" } else { "L" }));
    }
    html! {
        svg class="enso" width=(size) height=(size) viewBox="0 0 24 24" aria-hidden="true" {
            path d=(d) {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_civil() {
        assert_eq!(date(Timestamp::from(0)), "1 Jan 1970");
        assert_eq!(date(Timestamp::from(1_709_251_200)), "1 Mar 2024");
        assert_eq!(
            full_time(Timestamp::from(1_709_251_200 + 14 * 3_600 + 5 * 60)),
            "1 Mar 2024, 14:05 UTC"
        );
    }

    #[test]
    fn links_in_posts() {
        let none = HashMap::new();
        let html = content("see https://example.com/x. and nostr:npub1sg6plzptd64u62a878hep2kev88swjh3tw00gjsfl8f237lmu63q0uf63m <b>", &none).into_string();
        assert!(
            html.contains(r#"<a href="https://example.com/x" target="_blank""#),
            "{html}"
        );
        assert!(html.contains(">example.com/x</a>. and "), "{html}");
        assert!(html.contains(r#"class="mention" href="/p/npub1sg6plzptd64u62a878hep2kev88swjh3tw00gjsfl8f237lmu63q0uf63m""#), "{html}");
        assert!(html.ends_with(" &lt;b&gt;"), "text stays escaped: {html}");
        // Not at a word's start: left as text.
        assert_eq!(content("xhttps://a.b", &none).into_string(), "xhttps://a.b");
    }

    #[test]
    fn image_urls_are_escaped() {
        assert_eq!(
            img_url("https://a.b/c d?x=1&y", true),
            "/img?u=https%3A%2F%2Fa.b%2Fc%20d%3Fx%3D1%26y&t=1"
        );
    }
}
