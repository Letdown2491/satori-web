//! Shared pieces of pages: names, keys, ages, avatars, and the image route
//! every picture goes through.

use std::collections::HashMap;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::manager::Profile;
use satori_core::nip::bud10;
use serde::Deserialize;

use crate::media::Files;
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

/// How long a picture may take to come.
pub const PICTURE_WAIT: Duration = Duration::from_secs(15);

#[derive(Deserialize)]
pub struct ImgQuery {
    u: String,
    t: Option<String>,
    /// The post's author: a dead Blossom address heals from their servers.
    a: Option<String>,
    /// Say so when it can't be found: the post hides its address.
    s: Option<String>,
}

/// `/img?u=<url>`: the core fetches the picture (blocking private and
/// local addresses, caching on disk) and the browser gets the bytes. `t=1`
/// asks for the small rendition avatars use; `a=<author>` lets a dead
/// Blossom address heal from the author's other servers (NIP-B7); `s=1`
/// answers with a picture that says so when there is none.
pub async fn img(State(app): State<Shared>, Query(q): Query<ImgQuery>) -> Response {
    let author = q.a.as_deref().and_then(|a| PublicKey::from_hex(a).ok());
    let mut rx = match author {
        Some(author) => app.core.fetch_image_from(q.u, author),
        None => app.core.fetch_image(q.u),
    };
    let got = tokio::time::timeout(PICTURE_WAIT, rx.recv()).await;
    let Ok(Some(Ok(image))) = got else {
        return if q.s.is_some() { missing() } else { blank() };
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

/// A 1×1 transparent PNG.
const BLANK_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x60, 0x60, 0x60, 0x60,
    0x00, 0x00, 0x00, 0x05, 0x00, 0x01, 0xA5, 0xF6, 0x45, 0x40, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

/// A picture that couldn't be fetched: a transparent pixel, so the page
/// shows the tile's own background rather than a broken-image icon (0.7's
/// serveBlank). Not cached: it may load next time.
fn blank() -> Response {
    stand_in(BLANK_PNG, "image/png")
}

/// The same for a picture in a post, in words. It has its own background,
/// since a picture doesn't know the page's theme, and room at its sides,
/// since a gallery crops to its middle.
const MISSING_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="480" height="270" viewBox="0 0 480 270"><rect width="480" height="270" fill="#3a362f"/><text x="240" y="140" text-anchor="middle" font-family="Inter, sans-serif" font-size="15" fill="#e6dec9">This picture isn't available.</text></svg>"##;

fn missing() -> Response {
    stand_in(MISSING_SVG.as_bytes(), "image/svg+xml")
}

fn stand_in(bytes: &'static [u8], mime: &'static str) -> Response {
    let mut res = bytes.into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    // Never a document, as for the pictures themselves.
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
    content_without(text, profiles, &[])
}

/// `content`, leaving out the links in `hidden`: the media under the
/// words shows those.
pub fn content_without(
    text: &str,
    profiles: &HashMap<PublicKey, Profile>,
    hidden: &[String],
) -> Markup {
    // Blank lines around a post would show as empty space.
    linked(text.trim(), profiles, hidden)
}

/// A run of text with its links, as it is: spaces at its ends kept (a
/// markdown run sits between bold and italic words).
pub fn inline(text: &str, profiles: &HashMap<PublicKey, Profile>) -> Markup {
    linked(text, profiles, &[])
}

fn linked(text: &str, profiles: &HashMap<PublicKey, Profile>, hidden: &[String]) -> Markup {
    let mut parts: Vec<Markup> = Vec::new();
    let mut plain = String::new();
    let hidden_files = Files::of(hidden.iter().map(String::as_str));
    // Where each kind of link comes next. Looked up again only once it's
    // passed, so a long post is searched once, not once per link.
    let lower = text.to_ascii_lowercase();
    let find = |scheme: &str, from: usize| {
        // `blossom:` in capitals is a link too; the others are as written.
        let within = if scheme == "blossom:" { &lower } else { text };
        within[from..].find(scheme).map(|i| from + i)
    };
    let mut links = ["https://", "http://", "nostr:", "blossom:"].map(|s| (s, find(s, 0)));
    let mut rest = text;
    while !rest.is_empty() {
        let here = text.len() - rest.len();
        for (scheme, at) in &mut links {
            if at.is_some_and(|at| at < here) {
                *at = find(scheme, here);
            }
        }
        let next = links
            .iter()
            .filter_map(|(_, at)| *at)
            .min()
            .map(|at| at - here);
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
        if hidden_files.get(word).is_some() {
            rest = &rest[consumed..];
            continue;
        }
        let link = if let Some(id) = word.strip_prefix("nostr:") {
            mention(id, profiles)
        } else if bud10::is_link(word) {
            // By its hash and file type. One that names no server has no
            // address to open, and stays as written.
            bud10::web_address(word).zip(bud10::label(word)).map(|(href, label)| {
                html! { a href=(href) target="_blank" rel="noopener noreferrer nofollow" { (label) } }
            })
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
    // A hidden link can leave blank lines behind it.
    let plain = if hidden.is_empty() {
        plain
    } else {
        plain.trim_end().to_owned()
    };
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
    if let Ok(c) = Nip19Coordinate::from_bech32(id) {
        let what = match u16::from(c.coordinate.kind) {
            30023 => "an article",
            30818 => "a wiki page",
            30817 => "a custom NIP",
            31922 | 31923 => "an event",
            30402 => "a listing",
            31871 => "an attestation",
            _ => "a post",
        };
        return Some(html! { a href={ "/a/" (id) } { (what) } });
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

/// Words from the core ("the signer declined") as a sentence: a capital
/// first and a full stop last, for messages that read like sentences
/// (design.md, Words).
pub fn sentence(s: &str) -> String {
    let s = s.trim().trim_end_matches('.');
    let mut c = s.chars();
    match c.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), c.as_str()),
        None => String::new(),
    }
}

/// A count with its noun, singular or plural.
pub fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// 1234567 as "1,234,567".
pub fn grouped(n: u64) -> String {
    let n = n.to_string();
    let mut out = String::new();
    for (i, c) in n.chars().enumerate() {
        if i > 0 && (n.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "1 sat", "2,100 sats".
pub fn sats(n: u64) -> String {
    format!("{} {}", grouped(n), if n == 1 { "sat" } else { "sats" })
}

/// A confirmation (design.md, States, dialogs and messages): a question
/// for a title, a sentence, then Cancel and the button that does it, on
/// the right with the main one last. `form` is the form that acts, its
/// submit button named for what it does ("Delete post", not "OK"). Opened
/// by `confirm_opener`, it is a declarative popover, so it works without
/// JavaScript.
pub fn confirm(id: &str, title: &str, sentence: &str, form: Markup) -> Markup {
    html! {
        div id=(id) popover class="dialog" role="alertdialog" aria-labelledby={ (id) "-t" } aria-describedby={ (id) "-d" } {
            h2 id={ (id) "-t" } { (title) }
            p id={ (id) "-d" } { (sentence) }
            div class="dialog-buttons" {
                button type="button" popovertarget=(id) popovertargetaction="hide" { "Cancel" }
                (form)
            }
        }
    }
}

/// A fresh id for a [`confirm`] dialog: the same menu can be on a page
/// twice (its ⋮ and its right-click), so the post's id isn't enough.
pub fn dialog_id(what: &str) -> String {
    unique_id(&format!("confirm-{what}"))
}

/// An id no other element has, on any page.
pub fn unique_id(what: &str) -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    format!(
        "{what}-{}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

/// Placeholder rows where a list will appear (desktop's `skeleton_rows`,
/// D115): a disc and three bars per row, static, with no shimmer.
/// Screen readers hear `label` instead.
pub fn skeleton(label: &str) -> Markup {
    html! {
        div class="skeleton" role="status" {
            span class="visually-hidden" { (label) }
            @for i in 0..4 {
                div class={ "skeleton-row r" (i) } aria-hidden="true" {
                    span class="disc" {}
                    span class="bars" { span {} span {} span {} }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn core_words_become_sentences() {
        assert_eq!(sentence("the signer declined"), "The signer declined.");
        assert_eq!(sentence("timed out."), "Timed out.");
        assert_eq!(sentence("  relay said: blocked  "), "Relay said: blocked.");
        assert_eq!(sentence(""), "");
    }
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
    fn blossom_links_in_posts() {
        const H: &str = "1aa5cbda3bfa7ee875418062e5e8cf4078d573c480b7bab9cedb564a00307da1";
        let none = HashMap::new();
        let link = format!("blossom:{H}.jpg?xs=b.example");
        // Shown under the words: its address isn't in them.
        let html = content_without(&format!("tea {link}"), &none, std::slice::from_ref(&link));
        assert_eq!(html.into_string(), "tea");
        // Played from its web address, the link hides too.
        let web = format!("https://b.example/{H}.jpg");
        let html = content_without(&format!("tea {link}"), &none, &[web]);
        assert_eq!(html.into_string(), "tea");
        // Not shown: a short link.
        let html = content(&link, &none).into_string();
        assert!(
            html.contains(&format!("href=\"https://b.example/{H}.jpg\"")),
            "{html}"
        );
        assert!(html.contains(">1aa5cbda….jpg</a>"), "{html}");
        let shout = link.replace("blossom:", "BLOSSOM:");
        let html = content_without(&format!("tea {shout}"), &none, std::slice::from_ref(&shout));
        assert_eq!(html.into_string(), "tea");
        // No server, or not a link at all: as written.
        for text in [
            format!("blossom:{H}"),
            "blossom:season".into(),
            "a blossom: x".into(),
        ] {
            assert_eq!(content(&text, &none).into_string(), text);
        }
    }

    #[test]
    fn the_blank_picture_is_a_picture() {
        let img = image::load_from_memory(BLANK_PNG).unwrap();
        assert_eq!((img.width(), img.height()), (1, 1));
    }

    #[test]
    fn image_urls_are_escaped() {
        assert_eq!(
            img_url("https://a.b/c d?x=1&y", true),
            "/img?u=https%3A%2F%2Fa.b%2Fc%20d%3Fx%3D1%26y&t=1"
        );
    }
}
