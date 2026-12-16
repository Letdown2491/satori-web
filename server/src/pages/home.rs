//! Home (design.md, Home): a feed whose source and type are chosen at its
//! top. The source is Follows, a hashtag or a relay, named as the feed's
//! title with a menu of the ones picked before and fields for a new one;
//! the types are tabs under it (D161, D162). Older posts load as you
//! scroll, to the end of history, where the ensō says you're caught up.
//!
//! New posts never move what you're reading: a pill at the top says how
//! many are waiting, and a click brings them in (D164). Right-click on the
//! pill hides it, and Settings, Feed brings it back.
//!
//! Without JavaScript the same pages work as plain links and forms:
//! "Older posts" opens the next page, and the pill doesn't show.

use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use serde::Deserialize;

use crate::form::Form;
use crate::pages::actions::{Mine, oob};
use crate::pages::compose::{At, Status};
use crate::pages::post;
use crate::pages::relays::{relay_url, urlencode};
use crate::pages::settings::{prefs, update_prefs};
use crate::shell::{self, Nav};
use crate::state::{App, Flash, Shared};

/// How long a page waits when the store has nothing and relays are slow.
const DEADLINE: Duration = Duration::from_secs(4);
/// How often the page asks whether new posts have come.
const NEW_POSTS_EVERY: &str = "every 30s visible";
/// How many sources the menu remembers.
const RECENT: usize = 8;

/// A feed's type (desktop's FeedType, #129): one type of post, or all.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FeedType {
    Notes,
    Articles,
    Photos,
    Videos,
    Polls,
    /// Kind 31871 attestations (#40, desktop D171).
    Attestations,
}

impl FeedType {
    const ALL: [FeedType; 6] = [
        FeedType::Notes,
        FeedType::Articles,
        FeedType::Photos,
        FeedType::Videos,
        FeedType::Polls,
        FeedType::Attestations,
    ];

    fn key(self) -> &'static str {
        match self {
            FeedType::Notes => "notes",
            FeedType::Articles => "articles",
            FeedType::Photos => "photos",
            FeedType::Videos => "videos",
            FeedType::Polls => "polls",
            FeedType::Attestations => "attestations",
        }
    }

    fn label(self) -> &'static str {
        match self {
            FeedType::Notes => "Notes",
            FeedType::Articles => "Articles",
            FeedType::Photos => "Photos",
            FeedType::Videos => "Videos",
            FeedType::Polls => "Polls",
            FeedType::Attestations => "Attestations",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == s)
    }

    /// Android's FeedContentFilter kinds, as desktop draws them: notes are
    /// notes and reposts, photos and videos the dedicated kinds, and polls
    /// leave out zap polls (6969), which Satori can't draw yet.
    fn kinds(self) -> Vec<Kind> {
        let kinds: &[u16] = match self {
            FeedType::Notes => &[1, 6],
            FeedType::Articles => &[30023],
            FeedType::Photos => &[20],
            FeedType::Videos => &[21, 22],
            FeedType::Polls => &[1068],
            FeedType::Attestations => &[31871],
        };
        kinds.iter().map(|k| Kind::Custom(*k)).collect()
    }
}

/// Where a feed's posts come from (desktop's Source, #129).
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Source {
    Follows,
    Hashtag(String),
    Relay(String),
}

impl Source {
    /// The feed's title and its name in the menu: a relay by its host.
    fn label(&self) -> String {
        match self {
            Source::Follows => "Follows".into(),
            Source::Hashtag(tag) => format!("#{tag}"),
            Source::Relay(url) => url
                .trim_start_matches("wss://")
                .trim_start_matches("ws://")
                .to_string(),
        }
    }

    /// The source's part of an address, `tag=…` or `relay=…`.
    fn query(&self) -> Option<String> {
        match self {
            Source::Follows => None,
            Source::Hashtag(tag) => Some(format!("tag={}", urlencode(tag))),
            Source::Relay(url) => Some(format!("relay={}", urlencode(url))),
        }
    }

    fn from_query(q: &str) -> Option<Source> {
        let (k, v) = q.split_once('=')?;
        let v: String = serde_urlencoded::from_str::<Vec<(String, String)>>(&format!("v={v}"))
            .ok()?
            .pop()?
            .1;
        match k {
            "tag" => hashtag(&v).map(Source::Hashtag),
            "relay" => relay_url(&v).map(Source::Relay),
            _ => None,
        }
    }
}

/// A hashtag as typed, made plain: no `#`, lowercase, one word.
fn hashtag(input: &str) -> Option<String> {
    let t = input.trim().trim_start_matches('#').to_lowercase();
    let ok = !t.is_empty()
        && t.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-');
    ok.then_some(t)
}

/// One home feed: its source and type.
#[derive(Clone, PartialEq, Debug)]
pub struct Feed {
    source: Source,
    ty: Option<FeedType>,
}

impl Feed {
    /// Follows, every type: the feed a sign-in lands on.
    pub fn follows() -> Self {
        Feed {
            source: Source::Follows,
            ty: None,
        }
    }

    fn from(q: &HomeQuery) -> Self {
        let source = q
            .relay
            .as_deref()
            .and_then(relay_url)
            .map(Source::Relay)
            .or_else(|| q.tag.as_deref().and_then(hashtag).map(Source::Hashtag))
            .unwrap_or(Source::Follows);
        // Relays can't be filtered by type yet (design.md, Home).
        let ty = match source {
            Source::Relay(_) => None,
            _ => q.r#type.as_deref().and_then(FeedType::parse),
        };
        Feed { source, ty }
    }

    /// The query string, without its `?`.
    fn query(&self) -> String {
        let mut parts: Vec<String> = self.source.query().into_iter().collect();
        if let Some(t) = self.ty {
            parts.push(format!("type={}", t.key()));
        }
        parts.join("&")
    }

    fn url(&self) -> String {
        let q = self.query();
        if q.is_empty() {
            "/".into()
        } else {
            format!("/?{q}")
        }
    }

    /// The address of the page below `until`.
    fn older_url(&self, until: u64) -> String {
        let q = self.query();
        if q.is_empty() {
            format!("/?until={until}")
        } else {
            format!("/?{q}&until={until}")
        }
    }

    fn kinds(&self) -> Vec<Kind> {
        self.ty
            .map(FeedType::kinds)
            .unwrap_or_else(satori_core::store::visible_kinds)
    }

    /// The newest page.
    fn first(&self, app: &App) -> satori_core::manager::FeedRx {
        match &self.source {
            Source::Follows => {
                if app.bootstrapped.swap(true, Ordering::SeqCst) {
                    app.core.refresh(self.kinds(), None)
                } else {
                    app.core.bootstrap(self.kinds())
                }
            }
            Source::Hashtag(tag) => app.core.hashtag(tag.clone(), self.kinds()),
            Source::Relay(url) => app.core.relay_feed(url.clone(), None),
        }
    }

    /// The page below `until`.
    fn older(&self, app: &App, until: u64) -> satori_core::manager::FeedRx {
        match &self.source {
            Source::Follows => app.core.older(until, self.kinds()),
            Source::Hashtag(tag) => app.core.hashtag_older(tag.clone(), until, self.kinds()),
            Source::Relay(url) => app.core.relay_feed(url.clone(), Some(until)),
        }
    }

    fn deadline(&self) -> Duration {
        match self.source {
            Source::Follows => DEADLINE,
            _ => post::RELAY_READ,
        }
    }
}

#[derive(Deserialize, Default)]
pub struct HomeQuery {
    /// Show posts older than this (Unix seconds): the next page down.
    until: Option<u64>,
    /// Posts the previous page showed (`post::list`).
    seen: Option<String>,
    tag: Option<String>,
    relay: Option<String>,
    r#type: Option<String>,
}

pub async fn page(
    State(app): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<HomeQuery>,
) -> Response {
    let feed = Feed::from(&q);
    match q.until {
        Some(until) => {
            older(
                &app,
                &feed,
                until,
                q.seen.as_deref(),
                shell::is_fragment_request(&headers),
            )
            .await
        }
        None => render(&app, &feed).await,
    }
}

/// The first page: what the store has, topped up from relays.
pub async fn render(app: &App, feed: &Feed) -> Response {
    remember(&feed.source);
    let mut g = post::gather(feed.first(app), feed.deadline()).await;
    post::fill_profiles(&app.core, &mut g).await;
    let mine = Mine::now(app);
    let newest = g.notes.iter().map(|e| e.created_at.as_secs()).max();
    let empty = match (&feed.source, feed.ty) {
        (Source::Follows, None) => "No posts yet. Follow people to see their posts here.",
        (Source::Follows, Some(_)) => "None of the people you follow have posted this yet.",
        _ => "Nothing here yet.",
    };
    let body = html! {
        (types(feed))
        @if let Some(e) = &g.failed {
            div class="notice error" role="alert" {
                p { "Couldn't load this feed." }
                p class="detail" { (e) }
                a class="button" href=(feed.url()) { "Retry" }
            }
        }
        (new_posts(app, feed, newest, 0))
        @if g.notes.is_empty() && g.failed.is_none() {
            p class="state" { (empty) }
        } @else {
            div class="feed" { (post::list(&g, &mine, |until| feed.older_url(until))) }
        }
    };
    shell::page_with_heading(
        app,
        &feed.source.label(),
        Nav::Home,
        Some(source_menu(feed)),
        body,
    )
}

/// The feed's title, in the top bar: its source, with a menu of the
/// sources picked before and fields for a new one.
fn source_menu(feed: &Feed) -> Markup {
    let recent: Vec<Source> = prefs()
        .recent_sources
        .iter()
        .filter_map(|q| Source::from_query(q))
        .collect();
    let to = |source: &Source| {
        let ty = match source {
            Source::Relay(_) => None,
            _ => feed.ty,
        };
        Feed {
            source: source.clone(),
            ty,
        }
        .url()
    };
    html! {
        details class="source-menu" h-dismiss {
            summary aria-label={ "Feed source: " (feed.source.label()) } {
                h1 { (feed.source.label()) }
                svg class="icon" viewBox="0 0 24 24" aria-hidden="true" { path d="M6 9l6 6 6-6" {} }
            }
            div class="menu" role="menu" {
                @for s in std::iter::once(Source::Follows).chain(recent) {
                    a role="menuitemradio" aria-checked=(s == feed.source) href=(to(&s)) {
                        span class="check" aria-hidden="true" { @if s == feed.source { "✓" } }
                        (s.label())
                    }
                }
                hr;
                form method="get" action="/" class="source-field" {
                    label for="source-tag" { "Hashtag" }
                    input id="source-tag" type="text" name="tag" placeholder="#hashtag" autocomplete="off" required;
                    @if let Some(t) = feed.ty { input type="hidden" name="type" value=(t.key()); }
                }
                form method="get" action="/" class="source-field" {
                    label for="source-relay" { "Relay" }
                    input id="source-relay" type="text" name="relay" placeholder="relay.example.com" autocomplete="off" required;
                }
            }
        }
    }
}

/// The type tabs under the title, drawn like a profile's tabs (D162).
fn types(feed: &Feed) -> Markup {
    let with_type = |ty: Option<FeedType>| {
        Feed {
            source: feed.source.clone(),
            ty,
        }
        .url()
    };
    let relay = matches!(feed.source, Source::Relay(_));
    html! {
        nav class="feed-types" aria-label="Type of post" {
            @if relay {
                span aria-current="page" { "All" }
                @for t in FeedType::ALL {
                    span aria-disabled="true" title="Relays can't be filtered by type yet" { (t.label()) }
                }
            } @else {
                a href=(with_type(None)) aria-current=[feed.ty.is_none().then_some("page")] { "All" }
                @for t in FeedType::ALL {
                    a href=(with_type(Some(t))) aria-current=[(feed.ty == Some(t)).then_some("page")] { (t.label()) }
                }
            }
        }
    }
}

/// Keep a source at the top of the menu's recent ones.
fn remember(source: &Source) {
    let Some(q) = source.query() else {
        return;
    };
    let p = prefs();
    if p.recent_sources.first() == Some(&q) {
        return;
    }
    let _ = update_prefs(|p| {
        p.recent_sources.retain(|r| *r != q);
        p.recent_sources.insert(0, q);
        p.recent_sources.truncate(RECENT);
    });
}

/// The page below `until`. With JavaScript it's a fragment that replaces
/// the "Older posts" link it came from; without, a page of its own.
async fn older(app: &App, feed: &Feed, until: u64, seen: Option<&str>, fragment: bool) -> Response {
    let mut g = post::gather(feed.older(app, until), post::RELAY_READ).await;
    post::drop_seen(&mut g, seen);
    post::fill_profiles(&app.core, &mut g).await;
    if g.has_more.is_none() && g.failed.is_none() && !matches!(feed.source, Source::Relay(_)) {
        // No answer in time: offer the same page again rather than an end.
        g.failed = Some("The relays didn't answer in time.".into());
    }
    let mine = Mine::now(app);
    let again = format!("{}&seen={}", feed.older_url(until), seen.unwrap_or(""));
    let list = html! {
        @if let Some(e) = &g.failed {
            div class="notice error" role="alert" id="more" {
                p { "Couldn't load older posts." }
                p class="detail" { (e) }
                a class="button" href=(again) { "Retry" }
            }
        } @else {
            (post::list(&g, &mine, |until| feed.older_url(until)))
        }
    };
    let mut res = if fragment {
        shell::fragment(list)
    } else {
        shell::page(
            app,
            "Older posts",
            Nav::Home,
            html! {
                h1 class="visually-hidden" { "Older posts" }
                div class="feed" { (list) }
                p class="state" { a href=(feed.url()) { "Back to the newest posts" } }
            },
        )
    };
    // The same address answers with a fragment or a page.
    res.headers_mut()
        .insert(header::VARY, HeaderValue::from_static("H-Request"));
    res
}

// --- new posts (design.md, New posts; D164) --------------------------------

fn pill_hidden(app: &App) -> bool {
    app.new_posts_paused.load(Ordering::Relaxed) || prefs().new_posts_hidden
}

/// The slot the pill shows in, which asks every so often whether posts
/// newer than `since` have come. Nothing while the pill is hidden.
fn new_posts(app: &App, feed: &Feed, since: Option<u64>, n: usize) -> Markup {
    let Some(since) = since else {
        return html! {};
    };
    if pill_hidden(app) {
        return html! {};
    }
    let ask = {
        let q = feed.query();
        let sep = if q.is_empty() { "" } else { "&" };
        format!("/new-posts?since={since}{sep}{q}")
    };
    let label = match n {
        1 => "1 new post".to_string(),
        n if n > 99 => "99+ new posts".to_string(),
        n => format!("{n} new posts"),
    };
    html! {
        div id="new-posts" class="new-posts" h-get=(ask) h-trigger=(NEW_POSTS_EVERY) h-target="this" h-swap="outer" h-push-url="false" {
            @if n > 0 {
                a class="new-pill" href=(feed.url()) h-scroll="top" h-contextmenu="new-posts-menu"
                    title="Show new posts. Right-click to hide this button." {
                    "↑ " (label)
                }
                div id="new-posts-menu" class="context-menu" popover {
                    div class="menu" role="menu" {
                        form method="post" action="/new-posts/hide" h-target="#new-posts" h-swap="outer" {
                            input type="hidden" name="for" value="now";
                            button role="menuitem" { "Hide until Satori restarts" }
                        }
                        form method="post" action="/new-posts/hide" h-target="#new-posts" h-swap="outer" {
                            input type="hidden" name="for" value="good";
                            button role="menuitem" { "Hide forever" }
                        }
                    }
                }
            }
        }
    }
}

#[derive(Deserialize)]
pub struct NewPostsQuery {
    since: u64,
    tag: Option<String>,
    relay: Option<String>,
    r#type: Option<String>,
}

/// GET /new-posts: the pill, saying how many posts came after `since`.
pub async fn new_posts_piece(
    State(app): State<Shared>,
    Query(q): Query<NewPostsQuery>,
) -> Response {
    let feed = Feed::from(&HomeQuery {
        tag: q.tag,
        relay: q.relay,
        r#type: q.r#type,
        ..Default::default()
    });
    if pill_hidden(&app) {
        return shell::fragment(html! {});
    }
    let g = post::gather(feed.first(&app), feed.deadline()).await;
    let n = g
        .notes
        .iter()
        .filter(|e| e.created_at.as_secs() > q.since)
        .count();
    shell::fragment(new_posts(&app, &feed, Some(q.since), n))
}

#[derive(Deserialize)]
pub struct HideForm {
    r#for: String,
}

/// POST /new-posts/hide: hide the pill until the server restarts, or for
/// good (Settings, Feed brings it back).
pub async fn hide_new_posts(
    State(app): State<Shared>,
    headers: HeaderMap,
    Form(f): Form<HideForm>,
) -> Response {
    let said = if f.r#for == "good" {
        if let Err(e) = update_prefs(|p| p.new_posts_hidden = true) {
            return problem(
                &app,
                &headers,
                &format!(
                    "Couldn't save that. {}",
                    crate::render::sentence(&e.to_string())
                ),
            );
        }
        "New posts button hidden. Settings, Feed brings it back."
    } else {
        app.new_posts_paused.store(true, Ordering::Relaxed);
        "New posts button hidden until Satori restarts."
    };
    if shell::is_helm_request(&headers) {
        return shell::fragment(html! {
            (oob(crate::pages::compose::status_at(&Status::Note(said.into()), At::Toast)))
        });
    }
    app.flash(Flash::Ok(said.into()));
    Redirect::to("/").into_response()
}

fn problem(app: &App, headers: &HeaderMap, text: &str) -> Response {
    if shell::is_helm_request(headers) {
        return shell::fragment(html! {
            (oob(crate::pages::compose::status_at(&Status::Problem(text.into()), At::Toast)))
        });
    }
    app.flash(Flash::Error(text.into()));
    Redirect::to("/").into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(tag: Option<&str>, relay: Option<&str>, ty: Option<&str>) -> HomeQuery {
        HomeQuery {
            tag: tag.map(str::to_string),
            relay: relay.map(str::to_string),
            r#type: ty.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn a_feed_comes_from_its_address() {
        let f = Feed::from(&q(None, None, None));
        assert_eq!(
            (f.source.clone(), f.ty, f.url()),
            (Source::Follows, None, "/".into())
        );
        let f = Feed::from(&q(Some("#Nostr"), None, Some("articles")));
        assert_eq!(f.source, Source::Hashtag("nostr".into()));
        assert_eq!(f.url(), "/?tag=nostr&type=articles");
        assert_eq!(f.older_url(5), "/?tag=nostr&type=articles&until=5");
        // A relay has no types yet.
        let f = Feed::from(&q(None, Some("relay.example.com"), Some("notes")));
        assert_eq!(f.source, Source::Relay("wss://relay.example.com".into()));
        assert_eq!(f.ty, None);
        assert_eq!(f.url(), "/?relay=wss%3A%2F%2Frelay.example.com");
        // Nonsense falls back to Follows, all types.
        let f = Feed::from(&q(Some("two words"), Some("http://x"), Some("gifs")));
        assert_eq!((f.source, f.ty), (Source::Follows, None));
    }

    #[test]
    fn a_remembered_source_reads_back() {
        for s in [
            Source::Hashtag("tea".into()),
            Source::Relay("wss://relay.example.com".into()),
        ] {
            assert_eq!(Source::from_query(&s.query().unwrap()), Some(s));
        }
    }
}
