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
            let initial = profile
                .map(|p| p.display())
                .and_then(|n| n.chars().next())
                .or_else(|| pk.map(|_| '·'))
                .unwrap_or('·')
                .to_uppercase()
                .to_string();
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
    fn image_urls_are_escaped() {
        assert_eq!(
            img_url("https://a.b/c d?x=1&y", true),
            "/img?u=https%3A%2F%2Fa.b%2Fc%20d%3Fx%3D1%26y&t=1"
        );
    }
}
