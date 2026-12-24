//! The lightbox (desktop's D144): a post's pictures and videos over the
//! whole window, with ‹ and › for the others, Save, and ✕.
//!
//! There is no script for it. A click loads it into the page's empty
//! `#lightbox`, as any piece of a page; the keys are `h-key`; ✕ empties the
//! slot again, which is also what stops a video. Without JavaScript a
//! picture's link opens the picture, as links do.

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use serde::Deserialize;

use crate::media::{self, Asset};
use crate::pages::actions::oob;
use crate::pages::relays::urlencode;
use crate::render;
use crate::shell;
use crate::state::Shared;

/// Files one lightbox holds: they all travel in its address.
const MOST: usize = 20;
/// The part of a description that travels with them.
const ALT_CHARS: usize = 300;
/// How long they make it: proxies in front of a server often stop at 8 KB.
const LONGEST: usize = 7000;

#[derive(Clone, PartialEq, Debug)]
pub struct Item {
    pub url: String,
    pub video: bool,
    alt: String,
    poster: Option<String>,
    dim: Option<(u32, u32)>,
}

impl Item {
    pub fn picture(url: &str, alt: &str) -> Self {
        Item {
            url: url.to_owned(),
            video: false,
            alt: alt.trim().chars().take(ALT_CHARS).collect(),
            poster: None,
            dim: None,
        }
    }

    fn of(asset: &Asset) -> Option<Self> {
        match asset {
            Asset::Picture { url, alt, .. } => {
                Some(Item::picture(url, alt.as_deref().unwrap_or("")))
            }
            Asset::Video { url, poster, dim } => Some(Item {
                url: url.clone(),
                video: true,
                alt: String::new(),
                poster: poster.clone(),
                dim: *dim,
            }),
            _ => None,
        }
    }

    fn src(&self, author: &PublicKey) -> String {
        if self.video {
            media::video_url(&self.url)
        } else {
            format!("{}&s=1", media::picture_url(&self.url, author))
        }
    }
}

/// The pictures and videos a lightbox pages through.
pub struct Set {
    author: PublicKey,
    items: Vec<Item>,
}

impl Set {
    /// Only what this server would fetch: [`Set::read`] refuses an address
    /// with anything else in it, and the others would go with it.
    pub fn new(mut items: Vec<Item>, author: &PublicKey) -> Self {
        items.retain(|i| media::loadable(&i.url));
        items.truncate(MOST);
        let mut set = Set {
            author: *author,
            items,
        };
        // The last descriptions go first, then the last files.
        for i in (0..set.items.len()).rev() {
            if set.address(0, "").len() <= LONGEST {
                break;
            }
            set.items[i].alt.clear();
        }
        while set.address(0, "").len() > LONGEST {
            set.items.pop();
        }
        set
    }

    pub fn of(assets: &[Asset], author: &PublicKey) -> Self {
        let items = assets.iter().filter_map(Item::of).collect();
        Set::new(items, author)
    }

    /// The address of the lightbox at `url`, opened by the element `opener`.
    pub fn at(&self, url: &str, opener: &str) -> Option<String> {
        let at = self.items.iter().position(|i| i.url == url)?;
        Some(self.address(at, opener))
    }

    fn address(&self, at: usize, opener: &str) -> String {
        let mut to = format!("/lightbox?a={}&at={at}&r={opener}", self.author.to_hex());
        for item in &self.items {
            let kind = if item.video { "v" } else { "u" };
            to.push_str(&format!("&{kind}={}", urlencode(&item.url)));
            if !item.alt.is_empty() {
                to.push_str(&format!("&d={}", urlencode(&item.alt)));
            }
            if let Some(p) = &item.poster {
                to.push_str(&format!("&p={}", urlencode(p)));
            }
            if let Some((w, h)) = item.dim {
                to.push_str(&format!("&s={w}x{h}"));
            }
        }
        to
    }

    /// An address back to what it names: each file, then what is said of
    /// it. None when it names no file, or one this server wouldn't fetch.
    fn read(pairs: &[(String, String)]) -> Option<(Self, usize, String)> {
        let mut set = Set::new(
            vec![],
            &pairs
                .iter()
                .find(|(k, _)| k == "a")
                .and_then(|(_, v)| PublicKey::from_hex(v).ok())?,
        );
        let (mut at, mut opener) = (0, String::new());
        for (key, value) in pairs {
            match key.as_str() {
                "at" => at = value.parse().ok()?,
                "r" => {
                    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
                    opener = value.chars().filter(|c| plain(*c)).take(64).collect();
                }
                "u" | "v" => {
                    if !media::loadable(value) || set.items.len() == MOST {
                        return None;
                    }
                    let mut item = Item::picture(value, "");
                    item.video = key == "v";
                    set.items.push(item);
                }
                _ => {
                    let Some(item) = set.items.last_mut() else {
                        continue;
                    };
                    match key.as_str() {
                        "d" => item.alt = value.chars().take(ALT_CHARS).collect(),
                        "p" if media::loadable(value) => item.poster = Some(value.clone()),
                        "s" => {
                            item.dim = value
                                .split_once('x')
                                .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
                        }
                        _ => {}
                    }
                }
            }
        }
        (at < set.items.len()).then_some((set, at, opener))
    }
}

/// A picture's link: the lightbox, or without JavaScript the picture, where
/// [`open`] sends a plain visit. (helm.js asks for a link's own `href`.)
pub fn link(set: &Set, item: &Item, class: &str, label: Option<&str>, inner: Markup) -> Markup {
    let id = render::unique_id("media");
    let open = set.at(&item.url, &id);
    html! {
        a class=(class) id=(id) href=(open.clone().unwrap_or_else(|| item.src(&set.author))) target="_blank" rel="noopener" aria-label=[label]
            h-get[open.is_some()] h-target="#lightbox" h-swap="inner" h-push-url="false" h-focus="#lightbox-close" {
            (inner)
        }
    }
}

/// Ends the address a video's own button asks for: the post's player stops.
/// Turning to the others leaves the post alone.
const STOP: &str = "&stop=1";

/// A video in a post, with a button that opens it larger.
pub fn video(set: &Set, asset: &Asset) -> Markup {
    match Item::of(asset) {
        Some(item) => tile(set, &item, &render::unique_id("media")),
        None => html! {},
    }
}

fn tile(set: &Set, item: &Item, id: &str) -> Markup {
    let button = format!("{id}-open");
    html! {
        div class={ "media-item video-item " (media::shape(item.dim)) } id=(id) {
            // Nothing loads until you press play. Its size holds from the
            // first paint: the post's, or 16:9 until the browser knows
            // better.
            video controls preload="none" playsinline
                width=[item.dim.map(|(w, _)| w)] height=[item.dim.map(|(_, h)| h)]
                poster=[item.poster.as_deref().map(|p| media::picture_url(p, &set.author))] src=(item.src(&set.author)) {
                a href=(item.url) target="_blank" rel="noopener noreferrer nofollow" { "Open the video" }
            }
            @if let Some(open) = set.at(&item.url, &button).map(|open| open + STOP) {
                button type="button" class="video-open needs-js" id=(button) title="Open larger" aria-label="Open the video larger"
                    h-get=(open) h-target="#lightbox" h-swap="inner" h-push-url="false" h-focus="#lightbox-close" { (corners()) }
            }
        }
    }
}

fn corners() -> Markup {
    html! { svg class="icon" viewBox="0 0 24 24" aria-hidden="true" { path d="M14 4h6v6M20 4l-7 7M10 20H4v-6M4 20l7-7" {} } }
}

/// GET /lightbox: the files its address names, at one of them.
pub async fn open(headers: HeaderMap, Query(q): Query<Vec<(String, String)>>) -> Response {
    let Some((set, at, opener)) = Set::read(&q) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !shell::is_helm_request(&headers) {
        return Redirect::to(&set.items[at].src(&set.author)).into_response();
    }
    let stop = q.last().is_some_and(|(k, _)| k == "stop");
    shell::fragment(html! {
        (draw(&set, at, &opener))
        // The post's own player starts over, so it isn't heard behind this.
        @if let Some(id) = opener.strip_suffix("-open").filter(|_| stop) {
            (oob(tile(&set, &set.items[at], id)))
        }
    })
}

fn draw(set: &Set, at: usize, opener: &str) -> Markup {
    let (item, n) = (&set.items[at], set.items.len());
    let what = if item.video { "Video" } else { "Picture" };
    let title = if n > 1 {
        format!("{what} {} of {n}", at + 1)
    } else {
        what.to_owned()
    };
    let turn = |to: Option<usize>, class: &str, key: &str, label: &str, glyph: &str| {
        html! {
            @if let Some(to) = to.filter(|to| *to < n) {
                button type="button" class={ "lb-turn " (class) } h-key=(key) aria-label=(label)
                    h-get=(set.address(to, opener)) h-target="#lightbox" h-swap="inner" h-push-url="false" h-focus="#lightbox-close" { (glyph) }
            }
        }
    };
    // It's gone at once, whatever the server's answer takes, and the
    // reader is back on what they opened.
    let back = (!opener.is_empty()).then(|| format!("#{opener}"));
    html! {
        div class="lightbox" id="lightbox-open" role="dialog" aria-modal="true" aria-label=(title) {
            // The dark area: a click beside the picture closes.
            button type="button" class="lb-back" tabindex="-1" aria-hidden="true"
                h-get="/lightbox/close" h-target="#lightbox" h-swap="inner" h-push-url="false" h-focus=[back.as_deref()]
                h-optimistic="class:closing" h-optimistic-target="#lightbox-open" {}
            div class="lb-bar" {
                span class="lb-count" { @if n > 1 { (at + 1) " / " (n) } }
                a class="lb-save" href=(save_url(item, &set.author)) download=(save_name(item)) { "Save" }
                button type="button" class="lb-close" id="lightbox-close" h-key="Escape" aria-label="Close"
                    h-get="/lightbox/close" h-target="#lightbox" h-swap="inner" h-push-url="false" h-focus=[back.as_deref()]
                    h-optimistic="class:closing" h-optimistic-target="#lightbox-open" { "✕" }
            }
            @if item.video {
                video class="lb-media" controls autoplay playsinline
                    poster=[item.poster.as_deref().map(|p| media::picture_url(p, &set.author))] src=(item.src(&set.author)) {}
            } @else {
                img class="lb-media" src=(item.src(&set.author)) alt=(item.alt);
            }
            (turn(at.checked_sub(1), "prev", "ArrowLeft", "Previous", "‹"))
            (turn(Some(at + 1), "next", "ArrowRight", "Next", "›"))
        }
    }
}

/// GET /lightbox/close: nothing, which is what the slot then holds.
pub async fn close() -> Response {
    shell::fragment(html! {})
}

fn save_url(item: &Item, author: &PublicKey) -> String {
    if item.video {
        // The browser downloads it, a range at a time, as it plays it.
        return media::video_url(&item.url);
    }
    media::picture_url(&item.url, author).replacen("/img?", "/lightbox/save?", 1)
}

#[derive(Deserialize)]
pub struct SaveQuery {
    u: String,
    a: Option<String>,
}

/// GET /lightbox/save: a picture's original file. Posts show a copy no
/// larger than a screen needs.
pub async fn save(State(app): State<Shared>, Query(q): Query<SaveQuery>) -> Response {
    let author = q.a.as_deref().and_then(|a| PublicKey::from_hex(a).ok());
    let mut rx = app.core.picture_original(q.u.clone(), author);
    let got = tokio::time::timeout(render::PICTURE_WAIT, rx.recv()).await;
    let Ok(Some(Ok(bytes))) = got else {
        return (
            StatusCode::BAD_GATEWAY,
            "Couldn't get the picture. Try again in a moment.",
        )
            .into_response();
    };
    let name = file_name(&q.u, satori_core::media::picture_extension(&bytes));
    let mut res = bytes.into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    res
}

/// What the browser calls the file. The server knows better for a picture,
/// whose bytes it has, and its answer wins.
fn save_name(item: &Item) -> String {
    let ext = media::ext(&item.url).filter(|e| e.chars().all(|c| c.is_ascii_alphanumeric()));
    match (ext, item.video) {
        (Some(ext), true) => file_name(&item.url, &ext),
        (None, true) => file_name(&item.url, "mp4"),
        (_, false) => String::new(),
    }
}

/// A plain name for the file, from its address, with the ending its bytes
/// call for.
fn file_name(url: &str, ext: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let last = path.rsplit(['/', ':']).next().unwrap_or("");
    let stem = last.rsplit_once('.').map_or(last, |(stem, _)| stem);
    let plain = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    let stem: String = stem.chars().filter(plain).take(80).collect();
    let stem = if stem.is_empty() { "file" } else { &stem };
    format!("{stem}.{ext}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set() -> Set {
        let author = Keys::generate().public_key();
        let mut video = Item::picture("https://a.example/b.mp4?x=1&y=2", "");
        video.video = true;
        video.poster = Some("https://a.example/p.jpg".into());
        video.dim = Some((1080, 1920));
        Set::new(
            vec![
                Item::picture("https://a.example/a.jpg", "Tea & \"cake\""),
                video,
                Item::picture("https://a.example/c.jpg", ""),
            ],
            &author,
        )
    }

    fn read(address: &str) -> Option<(Set, usize, String)> {
        let query = address.split_once('?')?.1;
        Set::read(&serde_urlencoded::from_str::<Vec<(String, String)>>(query).ok()?)
    }

    #[test]
    fn an_address_carries_the_whole_set() {
        let set = set();
        let (back, at, opener) = read(&set.address(1, "media-7-open")).unwrap();
        assert_eq!((back.items, back.author), (set.items, set.author));
        assert_eq!((at, opener.as_str()), (1, "media-7-open"));
    }

    #[test]
    fn an_address_names_only_what_may_be_fetched() {
        let set = set();
        assert!(read(&set.address(3, "x")).is_none(), "past the end");
        let a = format!("/lightbox?a={}&at=0", set.author.to_hex());
        assert!(read(&a).is_none(), "nothing to show");
        for bad in ["http://127.0.0.1/a.jpg", "javascript:alert(1)", "/settings"] {
            assert!(
                read(&format!("{a}&u={}", urlencode(bad))).is_none(),
                "{bad}"
            );
        }
        // The opener becomes a selector and an id.
        let (_, _, opener) = read(&format!("{a}&u=https://a.example/a.jpg&r=x%22],*")).unwrap();
        assert_eq!(opener, "x");
    }

    #[test]
    fn one_bad_file_leaves_the_others() {
        let author = Keys::generate().public_key();
        let bad = Item::picture("http://127.0.0.1/a.jpg", "");
        let good = Item::picture("https://a.example/a.jpg", "");
        let set = Set::new(vec![bad.clone(), good.clone()], &author);
        let (back, at, _) = read(&set.at(&good.url, "x").unwrap()).unwrap();
        assert_eq!((back.items.len(), at), (1, 0));
        let html = link(&set, &bad, "c", None, html! {}).into_string();
        assert!(!html.contains("h-get"), "{html}");
    }

    #[test]
    fn it_turns_to_the_others_and_closes() {
        let set = set();
        let html = |at, opener| draw(&set, at, opener).into_string();
        let first = html(0, "media-1");
        assert!(
            first.contains("Picture 1 of 3")
                && first.contains("alt=\"Tea &amp; &quot;cake&quot;\"")
        );
        assert!(
            first.contains("ArrowRight") && !first.contains("ArrowLeft"),
            "{first}"
        );
        assert!(first.contains("h-key=\"Escape\"") && first.contains("h-focus=\"#media-1\""));
        assert!(!first.contains("h-oob"));
        let last = html(2, "media-1");
        assert!(
            last.contains("ArrowLeft") && !last.contains("ArrowRight"),
            "{last}"
        );
        let video = html(1, "media-2-open");
        assert!(
            video.contains("Video 2 of 3") && video.contains("autoplay"),
            "{video}"
        );
    }

    async fn asked(address: &str) -> String {
        let query = address.split_once('?').unwrap().1;
        let pairs = serde_urlencoded::from_str(query).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("H-Request", HeaderValue::from_static("true"));
        let body = open(headers, Query(pairs)).await.into_body();
        let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn only_opening_a_video_stops_the_posts() {
        let set = set();
        let tile = tile(&set, &set.items[1], "media-2").into_string();
        let button = tile.split("h-get=\"").nth(1).unwrap();
        let address = button.split('"').next().unwrap().replace("&amp;", "&");
        let opened = asked(&address).await;
        assert!(opened.contains("h-oob=\"outer\""), "{opened}");
        assert!(opened.contains("id=\"media-2\""), "{opened}");
        // Turning to a picture must not put that picture in the post.
        for at in [0, 2] {
            let turned = asked(&set.address(at, "media-2-open")).await;
            assert!(
                turned.contains("lb-media") && !turned.contains("h-oob"),
                "{turned}"
            );
        }
    }

    #[test]
    fn an_address_stays_short_enough_for_proxies() {
        let author = Keys::generate().public_key();
        let item = |i| Item::picture(&format!("https://a.example/{i}.jpg"), &"茶".repeat(400));
        let set = Set::new((0..30).map(item).collect(), &author);
        assert_eq!(set.items.len(), MOST, "descriptions go before pictures");
        assert!(!set.items[0].alt.is_empty() && set.items[MOST - 1].alt.is_empty());
        assert!(set.address(MOST - 1, "media-1").len() < 8000);
        let long = |i| Item::picture(&format!("https://a.example/{i}{}", "x".repeat(2000)), "");
        let set = Set::new((0..9).map(long).collect(), &author);
        assert_eq!(set.items.len(), 3);
    }

    #[test]
    fn a_saved_file_has_a_plain_name() {
        let name = |url| file_name(url, "png");
        assert_eq!(name("https://a.example/x/tea.jpg?w=9"), "tea.png");
        assert_eq!(name("https://a.example/te%22a\r\n.jpg"), "te22a.png");
        assert_eq!(name("https://a.example/"), "file.png");
        assert_eq!(name("blossom:abcd.jpg?xs=a.example"), "abcd.png");
        assert_eq!(save_name(&set().items[1]), "b.mp4");
    }
}
