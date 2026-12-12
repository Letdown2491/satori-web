//! Pictures and videos in posts (#13), as desktop shows them: what the
//! post's `imeta` tags describe (NIP-92), then picture and video links in
//! its words, Blossom hash addresses included. Every byte comes through
//! this server, so the browser never contacts a media host: pictures
//! through `/img` (with the author, so a dead Blossom address heals from
//! their other servers, NIP-B7), videos through `/video`, which hands the
//! browser's range requests to the core's guarded range proxy.

use std::collections::VecDeque;
use std::sync::Mutex;

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use maud::{Markup, html};
use nostr::prelude::*;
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
    },
}

impl Asset {
    pub fn url(&self) -> &str {
        match self {
            Asset::Picture { url, .. } | Asset::Video { url, .. } => url,
        }
    }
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

/// A post's media, in reading order, each once.
pub fn assets(ev: &Event) -> Vec<Asset> {
    let mut out: Vec<Asset> = Vec::new();
    let metas = satori_core::nip::imeta::parse(ev);
    let push = |a: Asset, out: &mut Vec<Asset>| {
        if !out.iter().any(|o| o.url() == a.url()) && satori_core::media::is_safe_media_url(a.url())
        {
            out.push(a);
        }
    };
    for word in ev.content.split_whitespace() {
        let url = word.trim_end_matches(['.', ',', '!', '?', ')', ';', ':', '"', '\'']);
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            continue;
        }
        let meta = metas.iter().find(|m| m.url == url);
        let mime = meta.and_then(|m| m.mime.as_deref()).unwrap_or("");
        let blob = satori_core::media::blossom_target(url).is_some();
        let asset = if mime.starts_with("video/") || (mime.is_empty() && is_video(url)) {
            Asset::Video {
                url: url.to_owned(),
                poster: meta.and_then(|m| m.poster.clone()),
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
        push(asset, &mut out);
    }
    out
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
                        a class="media-item" href=(picture_url(url, author)) target="_blank" rel="noopener" {
                            img src=(picture_url(url, author)) alt=(alt.as_deref().unwrap_or("")) loading="lazy" decoding="async"
                                style=[dim.filter(|_| shown.len() == 1).map(|(w, h)| format!("aspect-ratio: {w} / {h}"))];
                            @if more > 0 && i == shown.len() - 1 { span class="media-more" { "+" (more) } }
                        }
                    }
                    Asset::Video { url, poster } => {
                        // Nothing loads until you press play.
                        video class="media-item" controls preload="none" playsinline
                            poster=[poster.as_deref().map(|p| picture_url(p, author))] src=(video_url(url)) {
                            a href=(url) target="_blank" rel="noopener noreferrer nofollow" { "Open the video" }
                        }
                    }
                }
            }
        }
    }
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
    use super::*;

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

    #[test]
    fn an_untagged_blossom_address_is_a_picture() {
        let h = "1aa5cbda3bfa7ee875418062e5e8cf4078d573c480b7bab9cedb564a00307da1";
        let ev = note(&format!("https://b.example/{h}"), vec![]);
        assert!(matches!(assets(&ev).as_slice(), [Asset::Picture { .. }]));
    }
}
