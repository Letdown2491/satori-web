//! The page frame (design.md, Navigation): your avatar's menu, Home,
//! Search, Notifications, Messages and New post. Wide screens get desktop's
//! icon strip beside the page, narrow ones Android's header and bottom
//! tabs; the stylesheet picks.
//! Everything is HTML and CSS first: the menu is a `<details>`, and the
//! links are links.

use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use maud::{DOCTYPE, Markup, PreEscaped, html};

use crate::assets;
use crate::render;
use crate::state::{App, Flash};

/// Which navigation item the page belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    Home,
    Search,
    NewPost,
    Notifications,
    Messages,
    None,
}

/// Other sites never learn which page you came from. helm.js also relies on
/// it: with a referrer, "‹ Back" in a new tab would do nothing.
const REFERRER: &str = "no-referrer";

/// Without JavaScript, our own forms have to say where they come from: with
/// `no-referrer`, browsers send them with `Origin: null`, and the cross-site
/// check (auth.rs) refuses that over plain http. Other sites still learn nothing.
const REFERRER_NO_SCRIPT: &str = "same-origin";

/// The security headers every response carries. Images, fonts and scripts
/// all come from this server, so the browser never contacts anyone else
/// (0.7's posture, `src/http.ts`). The one exception is asked for: a
/// YouTube player, after Play is pressed (media.rs).
pub fn secure(mut res: Response) -> Response {
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; img-src 'self' data:; media-src 'self'; style-src 'self'; script-src 'self'; \
             connect-src 'self'; font-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'; \
             frame-src https://www.youtube-nocookie.com",
        ),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static(REFERRER));
    h.insert("X-Frame-Options", HeaderValue::from_static("DENY"));
    res
}

/// A piece of a page, for helm.js to swap in.
/// Show a response as the whole page at `url`, whatever element asked:
/// hext.js posts with fetch, which follows a redirect without changing
/// the page, and these headers (0.7's `LAND_ON_FEED`) swap the body in.
pub fn whole_page(mut res: Response, url: &str) -> Response {
    let h = res.headers_mut();
    if let Ok(v) = HeaderValue::from_str(url) {
        h.insert("H-Push-Url", v);
    }
    h.insert("H-Retarget", HeaderValue::from_static("body"));
    h.insert("H-Reselect", HeaderValue::from_static("body"));
    h.insert("H-Reswap", HeaderValue::from_static("inner"));
    res
}

/// Go to `url` with a fresh page load: helm.js answers `H-Redirect` with
/// one, and a plain request gets a 303. For what a swapped body would miss:
/// attributes on the root element, or an anchor to scroll to.
pub fn load(headers: &axum::http::HeaderMap, url: &str) -> Response {
    if is_helm_request(headers) {
        let mut res = ().into_response();
        if let Ok(v) = HeaderValue::from_str(url) {
            res.headers_mut().insert("H-Redirect", v);
        }
        return res;
    }
    axum::response::Redirect::to(url).into_response()
}

/// Whether helm.js sent the request (it answers `H-Redirect` with a full
/// page load).
pub fn is_helm_request(headers: &axum::http::HeaderMap) -> bool {
    headers.get("h-request").is_some_and(|v| v == "true")
}

/// Whether helm.js wants a piece of a page rather than a page. A boosted
/// link targets the body and wants the whole page.
pub fn is_fragment_request(headers: &axum::http::HeaderMap) -> bool {
    is_helm_request(headers) && headers.get("h-target").is_some_and(|t| t != "body")
}

/// Go to `url` after an action that a signer may have answered. helm.js
/// doesn't follow `H-Redirect` in a signed answer, so the page it gets loads
/// `url` itself, address and all.
pub fn go(headers: &axum::http::HeaderMap, url: &str) -> Response {
    if !is_helm_request(headers) {
        return axum::response::Redirect::to(url).into_response();
    }
    bare(
        "One moment",
        html! {
            p class="state" role="status" h-get=(url) h-trigger="load" h-target="body" h-select="body"
                h-swap="inner" h-push-url="true" {
                a href=(url) { "Continue" }
            }
        },
    )
}

pub fn fragment(m: Markup) -> Response {
    secure(m.into_response())
}

fn head(title: &str, extra: Option<Markup>) -> Markup {
    html! {
        head {
            @if let Some(extra) = extra { (extra) }
            meta charset="utf-8";
            meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover";
            meta name="referrer" content=(REFERRER);
            noscript { meta name="referrer" content=(REFERRER_NO_SCRIPT); }
            title { (title) " · Satori" }
            link rel="stylesheet" href=(assets::url("satori.css"));
            link rel="icon" href="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'%3E%3Ccircle cx='12' cy='12' r='9' fill='none' stroke='%23DF6A4F' stroke-width='2.4'/%3E%3C/svg%3E";
            script src=(assets::url("helm.js")) defer {}
            script type="module" src=(assets::url("hext.js")) {}
        }
    }
}

/// Shown while the extension signs (hext.js sets the hook).
fn toasts() -> Markup {
    html! {
        div class="toast signing-toast" role="status" aria-live="polite" {
            span class="sign-await" { "Waiting for your signer…" }
            span class="sign-work" { "Finishing up…" }
        }
    }
}

/// A page without the shell: sign-in and its waiting pages.
pub fn bare(title: &str, body: Markup) -> Response {
    bare_with(title, None, body)
}

/// `bare`, with something extra in the head (a no-JavaScript refresh).
pub fn bare_with(title: &str, head_extra: Option<Markup>, body: Markup) -> Response {
    let page = html! {
        (DOCTYPE)
        html lang="en" data-theme=[crate::pages::settings::theme().attr()] data-scale=[crate::pages::settings::scale_attr()] {
            (head(title, head_extra))
            body h-boost {
                div id="progress" aria-hidden="true" {}
                div h-error class="error-region" role="alert" aria-live="polite" {}
                (body)
                (toasts())
            }
        }
    };
    secure(page.into_response())
}

/// A signed-in page: the shell around `body`.
pub fn page(app: &App, title: &str, nav: Nav, body: Markup) -> Response {
    page_with_heading(app, title, nav, None, body)
}

/// A signed-in page whose top bar holds `heading` in place of its title,
/// as Home's holds the feed's source menu.
pub fn page_with_heading(
    app: &App,
    title: &str,
    nav: Nav,
    heading: Option<Markup>,
    body: Markup,
) -> Response {
    page_with_back(app, title, nav, heading, "/", body)
}

/// A page whose Back, when there's no history to go back through (a link
/// opened fresh, or no JavaScript), goes to `back` instead of Home.
pub fn page_with_back(
    app: &App,
    title: &str,
    nav: Nav,
    heading: Option<Markup>,
    back: &str,
    body: Markup,
) -> Response {
    frame(app, title, nav, heading, back, body, false)
}

/// Home in columns mode (#33): the columns fill the window beside the
/// strip, in place of the one centred column.
pub fn columns_page(app: &App, title: &str, body: Markup) -> Response {
    frame(app, title, Nav::Home, None, "/", body, true)
}

/// Where a column the strip adds is scrolled to: it arrives marked.
const FRESH: &str = ".column.fresh instant";

/// The strip's + in columns mode (desktop's add menu, D163): a feed
/// column, Notifications and Search while they have none, or a feed of a
/// hashtag or relay typed in.
fn add_menu(search_pinned: bool, notifs_pinned: bool) -> Markup {
    html! {
        details class="add-column" h-dismiss {
            summary title="Add column" {
                (icon(Icon::Plus)) span class="visually-hidden" { "Add column" }
            }
            div class="menu" role="menu" {
                form method="post" action="/columns/add" h-scroll=(FRESH) {
                    input type="hidden" name="kind" value="feed";
                    button role="menuitem" type="submit" { (icon(Icon::Stream)) "New feed column" }
                }
                @if !notifs_pinned {
                    form method="post" action="/columns/add" h-scroll=(FRESH) {
                        input type="hidden" name="kind" value="notifications";
                        button role="menuitem" type="submit" { (icon(Icon::Bell)) "Notifications" }
                    }
                }
                @if !search_pinned {
                    form method="post" action="/columns/add" h-scroll=(FRESH) {
                        input type="hidden" name="kind" value="search";
                        button role="menuitem" type="submit" { (icon(Icon::Search)) "Search" }
                    }
                }
                hr;
                form method="post" action="/columns/add" class="source-field" h-scroll=(FRESH) {
                    label for="add-tag" { "Hashtag" }
                    input id="add-tag" type="text" name="tag" placeholder="#hashtag" autocomplete="off" required;
                }
                form method="post" action="/columns/add" class="source-field" h-scroll=(FRESH) {
                    label for="add-relay" { "Relay" }
                    input id="add-relay" type="text" name="relay" placeholder="relay.example.com" autocomplete="off" required;
                }
            }
        }
    }
}

fn frame(
    app: &App,
    title: &str,
    nav: Nav,
    heading: Option<Markup>,
    back: &str,
    body: Markup,
    columns: bool,
) -> Response {
    let me = app.core.pubkey();
    let profile = me.and_then(|pk| app.core.profile_of(&pk));
    let name = match (&profile, me) {
        (Some(p), _) if !p.display().is_empty() => p.display(),
        (_, Some(pk)) => render::short_key(&pk),
        _ => String::new(),
    };
    let avatar = render::avatar(me.as_ref(), profile.as_ref(), "sm");
    let current = |n: Nav| if n == nav { Some("page") } else { None };
    let flash = app.flash.lock().unwrap().take();
    let unread =
        nav != Nav::Notifications && app.notif_unread.load(std::sync::atomic::Ordering::SeqCst);
    let dm_unread = app.core.dm_unread();
    let columns_on = crate::pages::settings::prefs().columns_on;
    let column_count = if columns_on {
        crate::pages::columns::count()
    } else {
        0
    };
    // In columns mode Search and Notifications are columns, so the strip
    // keeps their buttons only until they have one (desktop's rail).
    let (search_pinned, notifs_pinned) = if columns_on {
        crate::pages::columns::pinned()
    } else {
        (false, false)
    };
    let add_column = |kind: &str, title: &str, glyph: Markup| {
        html! {
            form method="post" action="/columns/add" class="strip-form" h-scroll=(FRESH) {
                input type="hidden" name="kind" value=(kind);
                button type="submit" title=(title) { (glyph) }
            }
        }
    };
    // Desktop's Columns button (D68): first under your avatar while the
    // mode is on, beside New post while it's off.
    let columns_button = html! {
        form method="post" action="/columns/toggle" class="strip-form" {
            button type="submit" title="Columns" aria-pressed=(if columns_on { "true" } else { "false" }) {
                (icon(Icon::Columns)) span class="visually-hidden" { "Columns" }
            }
        }
    };
    // A wallet with money in it is worth a question.
    let has_scruple = app.core.scruple().with_state(|s| s.exists);
    let sign_out = |class: &str, role: Option<&str>| {
        html! {
            form action="/logout" method="post" {
                button role=[role] class=(class) type="submit" { "Sign out" }
            }
        }
    };
    let you = html! {
        details class="you" {
            summary aria-label="Your menu" { (avatar) span class="you-name" { (name) } }
            div class="menu" role="menu" {
                @if let Some(pk) = me {
                    a role="menuitem" href={ "/p/" (render::npub(&pk)) } { "Profile" }
                }
                a role="menuitem" href="/bookmarks" { "Bookmarks" }
                a role="menuitem" href="/lists" { "Lists" }
                a role="menuitem" href="/drafts" { "Drafts" }
                a role="menuitem" href="/wallet" { "Wallet" }
                a role="menuitem" href="/network" { "Network" }
                hr;
                a role="menuitem" href="/settings" { "Settings" }
                hr;
                @if has_scruple {
                    button type="button" role="menuitem" class="danger" popovertarget="confirm-sign-out" { "Sign out" }
                } @else {
                    (sign_out("danger", Some("menuitem")))
                }
            }
        }
    };
    let page = html! {
        (DOCTYPE)
        html lang="en" data-theme=[crate::pages::settings::theme().attr()] data-scale=[crate::pages::settings::scale_attr()] {
            (head(title, None))
            body h-boost {
                div id="progress" aria-hidden="true" {}
                div class={ "shell" @if columns { " columns-mode" } } id="top" {
                    // Desktop's icon strip (D23): your avatar, then the
                    // screens, then New post. Each icon's name is read out
                    // and shown on hover.
                    aside class="strip" {
                        (you)
                        nav aria-label="Main" {
                            @if columns_on { (columns_button) }
                            // No Home in columns mode (D169): the columns are Home.
                            @if !columns_on {
                                a href="/" title="Home" aria-current=[current(Nav::Home)] {
                                    (icon(Icon::Stream)) span class="visually-hidden" { "Home" }
                                }
                            }
                            @if !columns_on {
                                a href="/search" title="Search" aria-current=[current(Nav::Search)] {
                                    (icon(Icon::Search)) span class="visually-hidden" { "Search" }
                                }
                            } @else if !search_pinned {
                                (add_column("search", "Search", html! { (icon(Icon::Search)) span class="visually-hidden" { "Search" } }))
                            }
                            @if !columns_on {
                                a href="/notifications" title="Notifications" aria-current=[current(Nav::Notifications)] {
                                    (icon(Icon::Bell)) span class="visually-hidden" { "Notifications" } (dot("dot-side", unread, false))
                                }
                            } @else if !notifs_pinned {
                                (add_column("notifications", "Notifications", html! { (icon(Icon::Bell)) span class="visually-hidden" { "Notifications" } (dot("dot-side", unread, false)) }))
                            }
                            a href="/messages" title="Messages" aria-current=[current(Nav::Messages)] {
                                (icon(Icon::Mail)) span class="visually-hidden" { "Messages" } (dot("dm-dot-side", dm_unread, false))
                            }
                            @if !columns_on { (columns_button) }
                            @if columns_on && column_count < crate::pages::columns::CAP {
                                (add_menu(search_pinned, notifs_pinned))
                            }
                            a class="new-post" href="/new" title="New post" aria-current=[current(Nav::NewPost)] {
                                (icon(Icon::Pen)) span class="visually-hidden" { "New post" }
                            }
                        }
                    }
                    div {
                        // Below Home, the page starts with "‹ Back · Title". On
                        // phones the tabs' own screens keep your avatar instead,
                        // as Android's do.
                        header class={ "topbar" @if nav != Nav::None { " tab-screen" } } {
                            (you)
                            @if nav != Nav::Home {
                                a class="back" href=(back) h-back { span aria-hidden="true" { "‹ " } "Back" }
                            }
                            @match heading {
                                Some(h) => (h),
                                None => h1 { (title) },
                            }
                        }
                        main id="main" {
                            div h-error class="error-region" role="alert" aria-live="polite" {}
                            @match flash {
                                Some(Flash::Ok(m)) => p class="notice ok" role="status" { (m) },
                                Some(Flash::Error(m)) => p class="notice error" role="alert" { (m) },
                                None => {},
                            }
                            (body)
                        }
                        // Back to the top (design.md, Back to top): shown
                        // once the reader is a few posts down.
                        a class={ "to-top" @if nav == Nav::Home { " home" } } href="#top" h-scroll-up aria-label="Back to top" title="Back to top" {
                            svg class="icon" viewBox="0 0 24 24" aria-hidden="true" { path d="M12 19V5M5 12l7-7 7 7" {} }
                        }
                    }
                }
                nav class="tabs" aria-label="Main" {
                    a href="/" aria-current=[current(Nav::Home)] { (icon(Icon::Home)) "Home" }
                    a href="/search" aria-current=[current(Nav::Search)] { (icon(Icon::Search)) "Search" }
                    a class="new-post" href="/new" aria-current=[current(Nav::NewPost)] { (icon(Icon::Plus)) "New post" }
                    a href="/notifications" aria-current=[current(Nav::Notifications)] {
                        span class="tab-icon" { (icon(Icon::Bell)) (dot("dot-tab", unread, false)) } "Notifications"
                    }
                    a href="/messages" aria-current=[current(Nav::Messages)] {
                        span class="tab-icon" { (icon(Icon::Mail)) (dot("dm-dot-tab", dm_unread, false)) } "Messages"
                    }
                }
                // The dot lights without a reload.
                div h-get="/notifications/dot" h-trigger="every 60s visible" h-swap="none" h-push-url="false" {}
                @if app.signer.in_browser() {
                    // Carries signer requests no page started (relay logins,
                    // private lists) to the extension.
                    div h-get="/signer/next" h-trigger="every 3s" h-swap="none" h-push-url="false" {}
                }
        @if has_scruple {
            (render::confirm(
                "confirm-sign-out",
                "Sign out?",
                "Your Scruple wallet stays on this server, encrypted. It opens again when you sign in.",
                sign_out("primary", None),
            ))
        }
                // Where a picture or video opens (lightbox.rs).
                div id="lightbox" {}
                (toasts())
                // What an action on a post says afterwards: a repost's
                // countdown and Undo, or why it didn't go through.
                div id="toast" class="toast note-toast" role="status" aria-live="polite" {}
                // "Copied", shown by the stylesheet while a copy item
                // carries helm.js's h-copied class.
                div class="toast copied-note" role="status" {
                    span data-copy="text" { "Copied text" }
                    span data-copy="id" { "Copied post ID" }
                    span data-copy="link" { "Copied link" }
                    span data-copy="json" { "Copied JSON" }
                }
            }
        }
    };
    secure(page.into_response())
}

// --- icons: stroke glyphs drawn to match desktop's icons.rs. The bell is the
// one desktop means to draw: its curves pass their points the wrong way
// round. -------------------------------------------------------------------

#[derive(Clone, Copy)]
pub enum Icon {
    Home,
    Bell,
    Plus,
    Reply,
    Heart,
    Zap,
    Repost,
    Bookmark,
    Dots,
    Mail,
    Search,
    Stream,
    Pen,
    Columns,
}

pub fn icon(which: Icon) -> Markup {
    let path = match which {
        Icon::Home => "M3 10.5 12 3l9 7.5V20a1 1 0 0 1-1 1h-5v-6H9v6H4a1 1 0 0 1-1-1z",
        Icon::Bell => "M12 4Q6 4.6 6 12v3.5h12V12Q18 4.6 12 4zM10 18.6Q12 20 14 18.6",
        Icon::Plus => "M12 5v14M5 12h14",
        Icon::Reply => "M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z",
        Icon::Heart => {
            "M20.84 4.61a5.5 5.5 0 0 0-7.78 0L12 5.67l-1.06-1.06a5.5 5.5 0 0 0-7.78 7.78l1.06 1.06L12 21.23l7.78-7.78 1.06-1.06a5.5 5.5 0 0 0 0-7.78z"
        }
        Icon::Zap => "M13 2 3 14h9l-1 8 10-12h-9z",
        Icon::Repost => {
            "M17 1.5l4 4-4 4M3 11.5v-2a4 4 0 0 1 4-4h14M7 22.5l-4-4 4-4M21 12.5v2a4 4 0 0 1-4 4H3"
        }
        Icon::Bookmark => "M19 21l-7-5-7 5V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2z",
        Icon::Dots => "M12 5h.01M12 12h.01M12 19h.01",
        Icon::Mail => {
            "M4 5h16a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1zM3.5 6.5 12 13l8.5-6.5"
        }
        Icon::Search => "M10.5 4.3a6.2 6.2 0 1 0 0 12.4 6.2 6.2 0 0 0 0-12.4zM15.2 15.2l5 5",
        // A timeline: three lines, each with a dot before it.
        Icon::Stream => "M10 6.5h9.5M10 12h9.5M10 17.5h9.5M4.8 6.5h.4M4.8 12h.4M4.8 17.5h.4",
        Icon::Pen => "M5 19l.9-3.3L17 4.6 19.4 7 8.8 18.6zM15.4 6.2l2.9 2.9",
        // Desktop's triptych: three pane strokes.
        Icon::Columns => "M5 5v14M12 5v14M19 5v14",
    };
    html! { svg class="icon" viewBox="0 0 24 24" aria-hidden="true" { path d=(path) {} } }
}

/// The unread dot on Notifications: one in the strip, one on the tab.
/// `oob` sends it beside a response, to replace the page's.
fn dot(id: &str, unread: bool, oob: bool) -> Markup {
    html! {
        span id=(id) class="dot" hidden[!unread] h-oob=[oob.then_some("outer")] {
            span class="visually-hidden" { ", unread" }
        }
    }
}

/// Both dots, for the poll that lights them without a reload.
pub fn notif_dots(unread: bool) -> Markup {
    html! { (dot("dot-side", unread, true)) (dot("dot-tab", unread, true)) }
}

/// The dots on Messages, the same way.
pub fn dm_dots(unread: bool) -> Markup {
    html! { (dot("dm-dot-side", unread, true)) (dot("dm-dot-tab", unread, true)) }
}

/// Raw markup for a QR code, drawn on the server (no script).
pub fn qr_svg(text: &str) -> Markup {
    match qrcode::QrCode::new(text.as_bytes()) {
        Ok(code) => {
            let svg = code
                .render::<qrcode::render::svg::Color<'_>>()
                .min_dimensions(200, 200)
                .quiet_zone(false)
                .build();
            // The library writes a standalone file; inside HTML the XML
            // declaration doesn't belong.
            let start = svg.find("<svg").unwrap_or(0);
            PreEscaped(svg[start..].to_owned())
        }
        Err(_) => html! {},
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, HeaderValue};

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(*k, HeaderValue::from_static(v));
        }
        h
    }

    /// A form sent without JavaScript has to pass auth.rs's check.
    #[test]
    fn our_own_forms_say_where_they_come_from() {
        let res = secure(().into_response());
        assert_eq!(res.headers()["referrer-policy"], "no-referrer");
        let page = head("t", None).into_string();
        assert!(
            page.contains(r#"<noscript><meta name="referrer" content="same-origin"></noscript>"#)
        );
    }

    /// A boosted link loads a whole page; a loader with its own target
    /// wants a piece. Sending a piece to a boosted link would drop the
    /// shell, and a page to a loader would nest one page in another.
    #[test]
    fn fragments_only_for_loaders_with_a_target() {
        assert!(is_fragment_request(&headers(&[
            ("h-request", "true"),
            ("h-target", "#more")
        ])));
        assert!(!is_fragment_request(&headers(&[
            ("h-request", "true"),
            ("h-target", "body")
        ])));
        assert!(!is_fragment_request(&headers(&[("h-request", "true")])));
        assert!(!is_fragment_request(&headers(&[("h-target", "#more")])));
        assert!(is_helm_request(&headers(&[("h-request", "true")])));
    }
}
