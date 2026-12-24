//! Pictures and videos in posts (#13), as desktop shows them: what the
//! post's `imeta` tags describe (NIP-92), then picture and video links in
//! its words, Blossom hash addresses included. Every byte comes through
//! this server, so the browser never contacts a media host: pictures
//! through `/img` (with the author, so a dead Blossom address heals from
//! their other servers, NIP-B7), videos through `/video`, which hands the
//! browser's range requests to the core's guarded range proxy.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::nip::bud10;
use satori_core::video_proxy::RangeProxy;
use serde::Deserialize;

use crate::state::Shared;

/// Pictures a post shows at most; more would bury the feed.
const MAX_SHOWN: usize = 4;
/// Videos with a range proxy open at once. Each is a loopback listener;
/// the oldest closes when a new one opens.
const OPEN_VIDEOS: usize = 6;

#[derive(Debug, Clone, PartialEq)]
pub enum Asset {
    Picture {
        url: String,
        dim: Option<(u32, u32)>,
        alt: Option<String>,
    },
    Video {
        url: String,
        poster: Option<String>,
        /// Its size from the post, so the box doesn't change as it loads.
        dim: Option<(u32, u32)>,
    },
    /// A voice note or a podcast episode.
    Audio { url: String },
    /// A YouTube video: its thumbnail, and nothing from Google until Play.
    YouTube { url: String, id: String },
}

impl Asset {
    pub fn url(&self) -> &str {
        match self {
            Asset::Picture { url, .. }
            | Asset::Video { url, .. }
            | Asset::Audio { url }
            | Asset::YouTube { url, .. } => url,
        }
    }
}

/// The video id of a YouTube link (watch?v=, youtu.be/, shorts/, live/):
/// 11 characters of A-Z, a-z, 0-9, - and _.
pub fn youtube_id(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let rest = rest
        .strip_prefix("www.")
        .or_else(|| rest.strip_prefix("m."))
        .unwrap_or(rest);
    let id = if let Some(r) = rest.strip_prefix("youtu.be/") {
        r.split(['?', '/', '&', '#']).next()?
    } else if let Some(r) = rest.strip_prefix("youtube.com/watch") {
        let (_, q) = r.split_once('?')?;
        q.split('&').find_map(|kv| kv.strip_prefix("v="))?
    } else {
        let r = rest
            .strip_prefix("youtube.com/shorts/")
            .or_else(|| rest.strip_prefix("youtube.com/live/"))?;
        r.split(['?', '/', '&', '#']).next()?
    };
    let ok = id.len() == 11
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    ok.then(|| id.to_string())
}

fn is_audio(url: &str) -> bool {
    matches!(
        ext(url).as_deref(),
        Some("mp3" | "m4a" | "ogg" | "oga" | "opus" | "wav" | "aac" | "flac")
    )
}

/// The file extension of a URL's last path segment, lowercase.
fn ext(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let last = path.rsplit('/').next().unwrap_or("");
    let (stem, ext) = last.rsplit_once('.')?;
    (!stem.is_empty()).then(|| ext.to_ascii_lowercase())
}

fn is_picture(url: &str) -> bool {
    matches!(
        ext(url).as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp" | "gif" | "avif")
    )
}

fn is_video(url: &str) -> bool {
    matches!(ext(url).as_deref(), Some("mp4" | "webm" | "mov" | "m4v"))
}

/// Where a player gets a file: a `blossom:` link's (#43) is at the first
/// server it names, and one that names none has nowhere to play from.
pub fn playable(url: &str) -> Option<String> {
    if bud10::is_link(url) {
        bud10::web_address(url)
    } else {
        Some(url.to_owned())
    }
}

/// Whether `/img` can load it: a web address the core's guard allows, or
/// a well-formed `blossom:` link.
pub fn loadable(url: &str) -> bool {
    satori_core::media::is_safe_media_url(url) || bud10::parse(url).is_some()
}

/// Files by address, to tell whether another address is one of them: the
/// same address, or its hash when either is a `blossom:` link. Each address
/// is read once, however many there are to compare: a post can hold
/// thousands.
pub struct Files<T> {
    urls: HashMap<String, T>,
    hashes: HashMap<String, T>,
    link_hashes: HashMap<String, T>,
}

impl<T: Copy> Files<T> {
    pub fn new() -> Self {
        Self {
            urls: HashMap::new(),
            hashes: HashMap::new(),
            link_hashes: HashMap::new(),
        }
    }

    pub fn get(&self, url: &str) -> Option<T> {
        self.urls.get(url).copied().or_else(|| {
            let hashes = if bud10::is_link(url) {
                &self.hashes
            } else if self.link_hashes.is_empty() {
                return None;
            } else {
                &self.link_hashes
            };
            let (hash, _) = satori_core::media::blossom_target(url)?;
            hashes.get(&hash).copied()
        })
    }

    /// Add `url`, and say whether it is a new file. The first of a file
    /// wins, but every way to name it is kept.
    pub fn add(&mut self, url: &str, value: T) -> bool {
        let had = self.get(url);
        let value = had.unwrap_or(value);
        self.urls.entry(url.to_owned()).or_insert(value);
        if let Some((hash, _)) = satori_core::media::blossom_target(url) {
            if bud10::is_link(url) {
                self.link_hashes.entry(hash.clone()).or_insert(value);
            }
            self.hashes.entry(hash).or_insert(value);
        }
        had.is_none()
    }
}

impl Files<()> {
    pub fn of<'a>(urls: impl IntoIterator<Item = &'a str>) -> Self {
        let mut files = Files::new();
        for url in urls {
            files.add(url, ());
        }
        files
    }
}

/// Media one post may bring. Only [`MAX_SHOWN`] show; the rest are counted.
const MAX_FILES: usize = 100;

/// A post's media, in reading order, each once.
pub fn assets(ev: &Event) -> Vec<Asset> {
    let mut out: Vec<Asset> = Vec::new();
    let metas = satori_core::nip::imeta::parse(ev);
    let mut described: Files<usize> = Files::new();
    for (ix, m) in metas.iter().enumerate() {
        described.add(&m.url, ix);
    }
    let mut had = Files::new();
    for word in ev.content.split_whitespace() {
        if out.len() == MAX_FILES {
            break;
        }
        let url = word.trim_end_matches(['.', ',', '!', '?', ')', ';', ':', '"', '\'']);
        if !(url.starts_with("https://") || url.starts_with("http://") || bud10::is_link(url)) {
            continue;
        }
        let meta = described.get(url).map(|ix| &metas[ix]);
        let mime = meta.and_then(|m| m.mime.as_deref()).unwrap_or("");
        // A bare hash says nothing about the file; most are pictures.
        let blob = satori_core::media::blossom_target(url).is_some_and(|(_, ext)| ext.is_empty());
        if let Some(id) = youtube_id(url) {
            if had.add(url, ()) {
                out.push(Asset::YouTube {
                    url: url.to_owned(),
                    id,
                });
            }
            continue;
        }
        let asset = if mime.starts_with("audio/") || (mime.is_empty() && is_audio(url)) {
            let Some(url) = playable(url) else { continue };
            Asset::Audio { url }
        } else if mime.starts_with("video/") || (mime.is_empty() && is_video(url)) {
            let Some(url) = playable(url) else { continue };
            Asset::Video {
                url,
                poster: meta.and_then(|m| m.poster.clone()),
                dim: meta.and_then(|m| m.dim),
            }
        } else if mime.starts_with("image/") || is_picture(url) || (blob && mime.is_empty()) {
            Asset::Picture {
                url: url.to_owned(),
                dim: meta.and_then(|m| m.dim),
                alt: meta.and_then(|m| m.alt.clone()),
            }
        } else {
            continue;
        };
        if loadable(asset.url()) && had.add(asset.url(), ()) {
            out.push(asset);
        }
    }
    out
}

/// The files a post's `imeta` tags describe, whether or not its words
/// link them: a picture post (NIP-68) or a video post (NIP-71) keeps its
/// files there, with the words as the caption. `audio` reads any file
/// as sound (a voice note's .webm is audio).
pub fn tagged_assets(ev: &Event, audio: bool) -> Vec<Asset> {
    let mut out: Vec<Asset> = Vec::new();
    let mut had = Files::new();
    for m in satori_core::nip::imeta::parse(ev) {
        if out.len() == MAX_FILES {
            break;
        }
        if !loadable(&m.url) || had.get(&m.url).is_some() {
            continue;
        }
        let mime = m.mime.as_deref().unwrap_or("");
        let asset = if audio || mime.starts_with("audio/") || (mime.is_empty() && is_audio(&m.url))
        {
            let Some(url) = playable(&m.url) else {
                continue;
            };
            Asset::Audio { url }
        } else if mime.starts_with("video/") || (mime.is_empty() && is_video(&m.url)) {
            let Some(url) = playable(&m.url) else {
                continue;
            };
            Asset::Video {
                url,
                poster: m.poster.clone(),
                dim: m.dim,
            }
        } else {
            Asset::Picture {
                url: m.url.clone(),
                dim: m.dim,
                alt: m.alt.clone(),
            }
        };
        had.add(asset.url(), ());
        out.push(asset);
    }
    out
}

/// A file event's file (NIP-94, kind 1063): a picture, video or sound
/// named by its `url` and `m` tags.
pub fn file_asset(ev: &Event) -> Option<Asset> {
    let tag = |name: &str| {
        ev.tags.iter().find_map(|t| {
            let s = t.as_slice();
            (s.first().map(String::as_str) == Some(name))
                .then(|| s.get(1).cloned())
                .flatten()
        })
    };
    let url = tag("url").filter(|u| loadable(u))?;
    let mime = tag("m").unwrap_or_default();
    let dim = tag("dim").and_then(|d| {
        let (w, h) = d.split_once('x')?;
        Some((w.parse().ok()?, h.parse().ok()?))
    });
    Some(
        if mime.starts_with("audio/") || (mime.is_empty() && is_audio(&url)) {
            Asset::Audio {
                url: playable(&url)?,
            }
        } else if mime.starts_with("video/") || (mime.is_empty() && is_video(&url)) {
            Asset::Video {
                url: playable(&url)?,
                poster: tag("thumb").or_else(|| tag("image")),
                dim,
            }
        } else if mime.starts_with("image/") || is_picture(&url) {
            Asset::Picture {
                url,
                dim,
                alt: tag("alt"),
            }
        } else {
            return None;
        },
    )
}

/// The addresses the words shouldn't show, because the media does.
pub fn hidden_links(assets: &[Asset]) -> Vec<String> {
    assets.iter().map(|a| a.url().to_owned()).collect()
}

/// The media under a post's words.
pub fn gallery(assets: &[Asset], author: &PublicKey) -> Markup {
    if assets.is_empty() {
        return html! {};
    }
    let shown = &assets[..assets.len().min(MAX_SHOWN)];
    let more = assets.len() - shown.len();
    let count = match shown.len() {
        1 => "one",
        2 => "two",
        _ => "many",
    };
    html! {
        div class={ "media " (count) } {
            @for (i, a) in shown.iter().enumerate() {
                @match a {
                    Asset::Picture { url, dim, alt } => {
                        @let hidden = if shown.len() == 1 { tall_hidden(*dim) } else { None };
                        div class={ "media-item" @if hidden.is_some() { " tall" } } {
                            // Named by the picture's description, or as a
                            // picture when it has none.
                            @let src = format!("{}&s=1", picture_url(url, author));
                            a class="media-link" href=(src) target="_blank" rel="noopener"
                                aria-label=[alt.as_deref().is_none_or(|a| a.trim().is_empty()).then_some("Open the picture")] {
                                img src=(src) alt=(alt.as_deref().unwrap_or("")) loading="lazy" decoding="async"
                                    width=[dim.map(|(w, _)| w)] height=[dim.map(|(_, h)| h)];
                                @if let Some(pct) = hidden {
                                    span class="tall-note" { "Tall image, " (pct) "% hidden. Open it to see it all." }
                                }
                                @if more > 0 && i == shown.len() - 1 { span class="media-more" { "+" (more) } }
                            }
                            // The description its author gave, behind a
                            // quiet badge (design.md, Media).
                            @if let Some(alt) = alt.as_deref().map(str::trim).filter(|a| !a.is_empty()) {
                                details class="alt-badge" {
                                    summary title="Image description" { "ALT" }
                                    p { (alt) }
                                }
                            }
                        }
                    }
                    Asset::Audio { url } => {
                        audio class="media-audio" controls preload="none" src=(video_url(url)) {
                            a href=(url) target="_blank" rel="noopener noreferrer nofollow" { "Open the audio" }
                        }
                    }
                    Asset::YouTube { url, id } => { (youtube(url, id)) }
                    Asset::Video { url, poster, dim } => {
                        // Nothing loads until you press play. Its size
                        // holds from the first paint: the post's, or 16:9
                        // until the browser knows better.
                        video class={ "media-item " (shape(*dim)) } controls preload="none" playsinline
                            width=[dim.map(|(w, _)| w)] height=[dim.map(|(_, h)| h)]
                            poster=[poster.as_deref().map(|p| picture_url(p, author))] src=(video_url(url)) {
                            a href=(url) target="_blank" rel="noopener noreferrer nofollow" { "Open the video" }
                        }
                    }
                }
            }
        }
    }
}

/// How tall a picture may be in a feed, as height over width (4:5, a
/// portrait photo's shape). The opened post shows it all.
const TALL: f64 = 1.25;

/// The share of a picture a feed hides, in percent, when its size says
/// it is taller than [`TALL`] allows (design.md, Media: "Feeds limit very
/// tall images and say how much is hidden"). None when it fits, or when
/// the post doesn't give its size.
fn tall_hidden(dim: Option<(u32, u32)>) -> Option<u32> {
    let (w, h) = dim.filter(|(w, h)| *w > 0 && *h > 0)?;
    let ratio = f64::from(h) / f64::from(w);
    let hidden = (1.0 - TALL / ratio) * 100.0;
    // Under a tenth hidden isn't worth a note, or a crop.
    (hidden >= 10.0).then(|| hidden.round() as u32)
}

/// The shape class a video's box takes before it loads: the nearest of
/// a few common ones to the size its post gives, 16:9 without one. A
/// class, not a style, because the page's CSP refuses inline styles;
/// the video itself fits inside with `contain`.
fn shape(dim: Option<(u32, u32)>) -> &'static str {
    const SHAPES: [(&str, f64); 6] = [
        ("r9x16", 16.0 / 9.0),
        ("r3x4", 4.0 / 3.0),
        ("r1x1", 1.0),
        ("r4x3", 3.0 / 4.0),
        ("r16x9", 9.0 / 16.0),
        ("r21x9", 9.0 / 21.0),
    ];
    let Some((w, h)) = dim.filter(|(w, h)| *w > 0 && *h > 0) else {
        return "r16x9";
    };
    let ratio = f64::from(h) / f64::from(w);
    SHAPES
        .iter()
        .min_by(|a, b| (a.1 - ratio).abs().total_cmp(&(b.1 - ratio).abs()))
        .map_or("r16x9", |s| s.0)
}

/// YouTube's facade: the thumbnail comes through this server, and the
/// player (youtube-nocookie) loads only when Play is pressed. Without
/// JavaScript, Play opens the video on YouTube.
fn youtube(url: &str, id: &str) -> Markup {
    let thumb =
        crate::render::img_url(&format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg"), false);
    html! {
        div class="media-item yt" id={ "yt-" (id) } {
            img src=(thumb) alt="" loading="lazy" decoding="async";
            a class="yt-play" href=(url) target="_blank" rel="noopener noreferrer nofollow"
                h-get={ "/yt/" (id) } h-target={ "#yt-" (id) } h-swap="outer" h-push-url="false" {
                span class="yt-button" aria-hidden="true" { "▶" }
                span class="visually-hidden" { "Play the YouTube video" }
            }
            span class="yt-label" { "YouTube" }
        }
    }
}

#[derive(Deserialize)]
pub struct YtPath {
    id: String,
}

/// GET /yt/{id}: the player, which loads from youtube-nocookie.com once
/// asked for. A plain visit goes to YouTube itself.
pub async fn youtube_player(
    axum::extract::Path(p): axum::extract::Path<YtPath>,
    headers: HeaderMap,
) -> Response {
    let url = format!("https://www.youtube.com/watch?v={}", p.id);
    if youtube_id(&url).is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !crate::shell::is_helm_request(&headers) {
        return axum::response::Redirect::to(&url).into_response();
    }
    crate::shell::fragment(html! {
        div class="media-item yt playing" id={ "yt-" (p.id) } {
            iframe src={ "https://www.youtube-nocookie.com/embed/" (p.id) "?autoplay=1" }
                title="YouTube video" allow="autoplay; encrypted-media; picture-in-picture; fullscreen"
                allowfullscreen referrerpolicy="strict-origin-when-cross-origin" {}
        }
    })
}

/// A picture through `/img`, with its author for NIP-B7 healing.
pub fn picture_url(url: &str, author: &PublicKey) -> String {
    format!(
        "{}&a={}",
        crate::render::img_url(url, false),
        author.to_hex()
    )
}

fn video_url(url: &str) -> String {
    crate::render::img_url(url, false).replacen("/img?", "/video?", 1)
}

/// The range proxies open now, newest last.
#[derive(Default)]
pub struct Videos(Mutex<VecDeque<(String, RangeProxy)>>);

impl Videos {
    /// The proxy for `origin`, opening one if needed.
    async fn proxy_uri(&self, origin: &str) -> Option<String> {
        if let Some((_, p)) = self.0.lock().unwrap().iter().find(|(o, _)| o == origin) {
            return Some(p.uri());
        }
        let owned = origin.to_owned();
        let proxy = tokio::task::spawn_blocking(move || satori_core::video_proxy::spawn(owned))
            .await
            .ok()?
            .ok()?;
        let uri = proxy.uri();
        let mut open = self.0.lock().unwrap();
        if open.len() >= OPEN_VIDEOS {
            open.pop_front();
        }
        open.push_back((origin.to_owned(), proxy));
        Some(uri)
    }
}

#[derive(Deserialize)]
pub struct VideoQuery {
    u: String,
}

/// `/video?u=<url>`: the video's bytes, a range at a time as the player
/// asks, fetched by the core's guarded proxy.
pub async fn video(
    State(app): State<Shared>,
    Query(q): Query<VideoQuery>,
    headers: HeaderMap,
) -> Response {
    if !satori_core::media::is_safe_media_url(&q.u) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(uri) = app.videos.proxy_uri(&q.u).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut req = loopback().get(&uri);
    if let Some(range) = headers.get(header::RANGE) {
        req = req.header(header::RANGE, range);
    }
    let Ok(upstream) = req.send().await else {
        return StatusCode::BAD_GATEWAY.into_response();
    };
    let status = upstream.status();
    let mut res = Response::builder().status(status.as_u16());
    for name in [
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::CONTENT_RANGE,
        header::ACCEPT_RANGES,
    ] {
        if let Some(v) = upstream.headers().get(&name) {
            res = res.header(name, v);
        }
    }
    let mut res = res
        .body(Body::from_stream(upstream.bytes_stream()))
        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response());
    let h = res.headers_mut();
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    res
}

/// A client for the core's loopback proxy only: no proxy of its own, no
/// redirects (the core follows them, guarded).
fn loopback() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("loopback client")
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn videos_take_the_nearest_shape() {
        assert_eq!(super::shape(Some((1080, 1920))), "r9x16");
        assert_eq!(super::shape(Some((1920, 1080))), "r16x9");
        assert_eq!(super::shape(Some((1000, 1000))), "r1x1");
        assert_eq!(super::shape(Some((640, 480))), "r4x3");
        assert_eq!(super::shape(None), "r16x9");
    }

    #[test]
    fn tall_pictures_say_how_much_is_hidden() {
        assert_eq!(super::tall_hidden(Some((1000, 1000))), None);
        assert_eq!(super::tall_hidden(Some((1000, 1300))), None);
        assert_eq!(super::tall_hidden(Some((1000, 2500))), Some(50));
        assert_eq!(super::tall_hidden(Some((1000, 5000))), Some(75));
        assert_eq!(super::tall_hidden(None), None);
        assert_eq!(super::tall_hidden(Some((0, 10))), None);
    }

    use super::*;

    #[test]
    fn youtube_links_name_their_video() {
        for url in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=1",
            "https://youtu.be/dQw4w9WgXcQ?si=x",
            "https://m.youtube.com/watch?feature=share&v=dQw4w9WgXcQ",
            "https://youtube.com/shorts/dQw4w9WgXcQ",
        ] {
            assert_eq!(youtube_id(url).as_deref(), Some("dQw4w9WgXcQ"), "{url}");
        }
        assert_eq!(youtube_id("https://youtube.com/watch?v=short"), None);
        assert_eq!(
            youtube_id("https://evil.example/youtu.be/dQw4w9WgXcQ"),
            None
        );
        assert_eq!(youtube_id("https://www.youtube.com/channel/UCxyz"), None);
    }

    fn note(content: &str, tags: Vec<Tag>) -> Event {
        let keys = Keys::generate();
        let unsigned = UnsignedEvent::new(
            keys.public_key(),
            Timestamp::now(),
            Kind::TextNote,
            tags,
            content,
        );
        keys.sign_event(unsigned).unwrap()
    }

    #[test]
    fn a_post_shows_its_pictures_and_videos_in_order() {
        let h = "1aa5cbda3bfa7ee875418062e5e8cf4078d573c480b7bab9cedb564a00307da1";
        let blob = format!("https://blossom.example/{h}");
        let ev = note(
            &format!(
                "look https://a.example/cat.JPG, and https://a.example/clip.mp4\n{blob}\nhttps://a.example/page https://a.example/cat.JPG http://127.0.0.1/x.png"
            ),
            vec![
                Tag::parse([
                    "imeta".to_string(),
                    format!("url {blob}"),
                    "m video/mp4".into(),
                ])
                .unwrap(),
            ],
        );
        let got: Vec<(bool, String)> = assets(&ev)
            .into_iter()
            .map(|a| (matches!(a, Asset::Video { .. }), a.url().to_owned()))
            .collect();
        assert_eq!(
            got,
            vec![
                (false, "https://a.example/cat.JPG".to_string()),
                (true, "https://a.example/clip.mp4".to_string()),
                (true, blob.clone()),
            ],
            "a page stays a link, repeats show once, nothing local"
        );
    }

    const HASH: &str = "1aa5cbda3bfa7ee875418062e5e8cf4078d573c480b7bab9cedb564a00307da1";

    #[test]
    fn a_blossom_link_is_a_picture() {
        // With servers and a file type, as posted, or only the hash.
        for link in [
            format!("blossom:{HASH}.jpg?xs=b.example&sz=5"),
            format!("blossom:{HASH}"),
        ] {
            let got = assets(&note(&format!("look {link}, nice"), vec![]));
            assert!(
                matches!(got.as_slice(), [Asset::Picture { url, .. }] if *url == link),
                "{link}: {got:?}"
            );
        }
        for not in [
            "blossom:1234.jpg".to_string(),
            "blossom:".into(),
            format!("blossom:{HASH}x"),
            format!("blossom:{HASH}.pdf?xs=b.example"),
        ] {
            assert_eq!(assets(&note(&not, vec![])), vec![], "{not}");
        }
        // The same in a post that keeps its files in tags.
        let imeta = |url: String| {
            Tag::parse([
                "imeta".to_string(),
                format!("url {url}"),
                "m image/jpeg".into(),
            ])
            .unwrap()
        };
        let link = format!("blossom:{HASH}.jpg?xs=b.example");
        let tagged = tagged_assets(&note("", vec![imeta(link)]), false);
        assert!(matches!(tagged.as_slice(), [Asset::Picture { .. }]));
        assert!(tagged_assets(&note("", vec![imeta("blossom:12".into())]), false).is_empty());
    }

    #[test]
    fn a_blossom_video_plays_from_the_server_it_names() {
        let ev = note(&format!("blossom:{HASH}.mp4?xs=b.example"), vec![]);
        let got = assets(&ev);
        assert!(
            matches!(got.as_slice(), [Asset::Video { url, .. }] if *url == format!("https://b.example/{HASH}.mp4")),
            "{got:?}"
        );
        assert!(assets(&note(&format!("blossom:{HASH}.mp4"), vec![])).is_empty());
    }

    #[test]
    fn a_file_named_two_ways_shows_once() {
        let ev = note(
            &format!("https://a.example/{HASH}.jpg blossom:{HASH}.jpg?xs=b.example"),
            vec![],
        );
        assert_eq!(assets(&ev).len(), 1);
        // Two web addresses are two pictures, as before.
        let ev = note(
            &format!("https://a.example/{HASH}.jpg https://b.example/{HASH}.jpg"),
            vec![],
        );
        assert_eq!(assets(&ev).len(), 2);
        // A link names the file wherever it is, also as its second name.
        let (a, b) = (
            format!("https://a.example/{HASH}.jpg"),
            format!("https://b.example/{HASH}.jpg"),
        );
        let mut files = Files::new();
        assert!(files.add(&a, 1) && files.get(&b).is_none());
        assert!(!files.add(&format!("blossom:{HASH}.jpg"), 2));
        assert_eq!(files.get(&b), Some(1));
    }

    /// Comparing every link with every other took seconds of a thread for
    /// one post. Unoptimized, this takes well under one.
    #[test]
    fn a_post_full_of_links_is_quick() {
        let links: Vec<String> = (0..4_000)
            .map(|i| format!("blossom:{i:064x}.jpg?xs=a.example&xs=b.example&xs=c.example"))
            .collect();
        let tags = links
            .iter()
            .map(|l| Tag::parse(["imeta".to_string(), format!("url {l}")]).unwrap());
        let ev = note(&links.join(" "), tags.collect());
        let start = std::time::Instant::now();
        let shown = assets(&ev);
        let tagged = tagged_assets(&ev, false);
        let words =
            crate::render::content_without(&ev.content, &HashMap::new(), &hidden_links(&shown));
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
        assert_eq!((shown.len(), tagged.len()), (MAX_FILES, MAX_FILES));
        assert!(!words.into_string().contains(&links[0]));
    }

    #[test]
    fn an_untagged_blossom_address_is_a_picture() {
        let h = "1aa5cbda3bfa7ee875418062e5e8cf4078d573c480b7bab9cedb564a00307da1";
        let ev = note(&format!("https://b.example/{h}"), vec![]);
        assert!(matches!(assets(&ev).as_slice(), [Asset::Picture { .. }]));
    }
}
