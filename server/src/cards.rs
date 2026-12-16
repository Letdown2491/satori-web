//! Every kind of post Satori shows, each in its own card (#15), the way
//! desktop's views/cards.rs lays them out: the core reads each kind
//! (satori_core::nip), this renders it.
//!
//! A card is plain HTML with links and forms, like the rest of the app:
//! a poll votes with a form, an event's RSVP is three buttons, a goal's
//! progress and a quoted post load in place when they come into view.
//! Without JavaScript each of those is an ordinary link or form.
//!
//! In a feed a card is a summary; on its own page (`Place::Opened`) an
//! article, wiki page or custom NIP reads in full. A kind Satori doesn't
//! know shows the description its author gave (NIP-31 `alt`), or says it
//! can't show it, never raw data dressed as a note.

use std::collections::HashMap;

use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::manager::Profile;
use satori_core::nip::{
    article, attestation, calendar, classified, comment, fields, goal, highlight, podcast, poll,
    repo, wiki,
};

use crate::markdown;
use crate::media::{self, Asset};
use crate::pages::post::{Place, note_id};
use crate::render;

/// About 12 lines of a feed's width: longer posts fold behind "Show more".
const LONG_CHARS: usize = 700;
const LONG_LINES: usize = 12;
/// The most of a code snippet a feed shows.
const CODE_SHOWN: usize = 2000;

/// The body of a post: what its kind shows, under the name and time.
pub fn body(ev: &Event, profiles: &HashMap<PublicKey, Profile>, place: Place) -> Markup {
    let kind = u16::from(ev.kind);
    match kind {
        1 | 1111 => note(ev, profiles, place),
        20 => picture(ev, profiles, place),
        21 | 22 | 34235 | 34236 => video(ev, profiles, place),
        1063 => file(ev, profiles, place),
        54 => podcast_card(ev, profiles, place),
        1222 | 1244 => voice(ev, profiles, place),
        1337 => code(ev, place),
        1068 => poll_card(ev, profiles, place),
        9041 => goal_card(ev, profiles, place),
        9802 => highlight_card(ev, profiles),
        30023 => article_card(ev, profiles, place),
        30402 => classified_card(ev, profiles, place),
        30617 => repo_card(ev),
        30817 => custom_nip(ev, profiles, place),
        30818 => wiki_card(ev, profiles, place),
        31922 | 31923 => calendar_card(ev, profiles, place),
        31871 => attestation_card(ev, profiles, place),
        _ => match fields::alt_description(ev) {
            Some(alt) => html! {
                p class="kicker" { "Kind " (kind) }
                p class="card-meta" { (alt) }
            },
            None => html! { p class="card-meta" { "Satori can't show kind " (kind) " yet." } },
        },
    }
}

/// Whether a post's answers are comments (NIP-22) rather than replies:
/// everything but a note and a repost.
pub fn takes_comments(ev: &Event) -> bool {
    !matches!(ev.kind, Kind::TextNote) && !crate::pages::post::is_repost(ev.kind)
}

/// The link to a post's own page.
pub fn link(ev: &Event) -> String {
    format!("/e/{}", note_id(&ev.id))
}

// --- shared pieces -------------------------------------------------------

fn kicker(text: &str) -> Markup {
    html! { p class="kicker" { (text) } }
}

fn title(text: &str) -> Markup {
    html! { h3 class="card-title" { (text) } }
}

fn meta(text: &str) -> Markup {
    html! { p class="card-meta" { (text) } }
}

/// The value of a post's first tag of this name.
fn tag_value(ev: &Event, name: &str) -> Option<String> {
    ev.tags.iter().find_map(|t| {
        let s = t.as_slice();
        (s.first().map(String::as_str) == Some(name))
            .then(|| s.get(1).cloned())
            .flatten()
            .filter(|v| !v.trim().is_empty())
    })
}

/// Words with their links and the media under them, folded behind "Show
/// more" when a feed would be buried by them.
fn words_and_media(
    ev: &Event,
    text: &str,
    profiles: &HashMap<PublicKey, Profile>,
    place: Place,
    extra: &[Asset],
) -> Markup {
    let mut assets = extra.to_vec();
    for a in media::assets(ev) {
        if !assets.iter().any(|x| x.url() == a.url()) {
            assets.push(a);
        }
    }
    let quotes = if place == Place::Embed {
        Vec::new()
    } else {
        quoted(text)
    };
    let mut hidden = media::hidden_links(&assets);
    hidden.extend(quotes.iter().map(|q| format!("nostr:{q}")));
    let words = render::content_without(text, profiles, &hidden);
    let long = matches!(place, Place::Feed | Place::Embed)
        && (text.chars().count() > LONG_CHARS || text.lines().count() > LONG_LINES);
    let fold_id = format!("more-{}", &ev.id.to_hex()[..12]);
    html! {
        @if text.trim().is_empty() {
        } @else if long {
            // A checkbox and its label: works without JavaScript.
            div class="fold" {
                input type="checkbox" class="fold-toggle visually-hidden" id=(fold_id);
                div class="content" { (words) }
                label for=(fold_id) class="fold-more" { "Show more" }
            }
        } @else {
            div class="content" { (words) }
        }
        (media::gallery(&assets, &ev.pubkey))
        @for q in &quotes { (quote_slot(q)) }
    }
}

/// The posts a text quotes (`nostr:note`, `nevent`, `naddr`), each once,
/// at most three.
fn quoted(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let Some(id) = word.split("nostr:").nth(1) else {
            continue;
        };
        let id = id.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
        let ok = (id.starts_with("note1") || id.starts_with("nevent1") || id.starts_with("naddr1"))
            && id.chars().all(|c| c.is_ascii_alphanumeric());
        if ok && !out.iter().any(|o| o == id) {
            out.push(id.to_string());
        }
        if out.len() == 3 {
            break;
        }
    }
    out
}

/// Where a quoted post shows: it loads as it comes into view, and without
/// JavaScript it's a link.
fn quote_slot(id: &str) -> Markup {
    let page = if id.starts_with("naddr1") {
        format!("/a/{id}")
    } else {
        format!("/e/{id}")
    };
    html! {
        div class="quote" h-get={ "/embed/" (id) } h-trigger="intersect once" h-target="this" h-swap="outer" h-push-url="false" {
            a href=(page) { "Quoted post" }
        }
    }
}

// --- notes and comments ----------------------------------------------------

fn note(ev: &Event, profiles: &HashMap<PublicKey, Profile>, place: Place) -> Markup {
    html! {
        // NIP-14: a subject line is the post's headline.
        @if let Some(s) = fields::subject_title(ev) { (title(&s)) }
        (words_and_media(ev, &ev.content, profiles, place, &[]))
    }
}

/// "Comment on an article" (NIP-22): what a comment answers, linked.
pub fn comment_context(ev: &Event) -> Markup {
    if ev.kind != Kind::Comment {
        return html! {};
    }
    let refs = comment::parse_refs(ev);
    let what = |k: Option<u16>| match k {
        Some(30023) => "an article",
        Some(20) => "a picture",
        Some(21 | 22 | 34235 | 34236) => "a video",
        Some(1068) => "a poll",
        Some(31871) => "an attestation",
        Some(30818) => "a wiki page",
        Some(31922) | Some(31923) => "an event",
        Some(1111) => "a comment",
        _ => "a post",
    };
    let href = |r: &comment::Ref| match r {
        comment::Ref::Event(id) => Some(format!("/e/{}", note_id(id))),
        comment::Ref::Address { kind, author, d } => Coordinate::new(Kind::from(*kind), *author)
            .identifier(d)
            .to_bech32()
            .ok()
            .map(|a| format!("/a/{a}")),
        comment::Ref::Url(u) if u.starts_with("https://") || u.starts_with("http://") => {
            Some(u.clone())
        }
        comment::Ref::Url(_) => None,
    };
    let Some(root) = refs.root.as_ref().or(refs.parent.as_ref()) else {
        return html! {};
    };
    let root_kind = if refs.root.is_some() {
        refs.root_kind
    } else {
        refs.parent_kind
    };
    // Answering another comment, not the root itself.
    let reply = refs
        .parent
        .as_ref()
        .filter(|p| refs.parent_kind == Some(1111) && Some(*p) != refs.root.as_ref())
        .and_then(href);
    html! {
        p class="context" {
            "Comment on "
            @match href(root) {
                Some(h) if h.starts_with('/') => a href=(h) { (what(root_kind)) },
                Some(h) => a href=(h) target="_blank" rel="noopener noreferrer nofollow" { (short_url(&h)) },
                None => (what(root_kind)),
            }
            @if let Some(r) = reply { " · in reply to " a href=(r) { "a comment" } }
        }
    }
}

// --- pictures, video, sound ------------------------------------------------

fn picture(ev: &Event, profiles: &HashMap<PublicKey, Profile>, place: Place) -> Markup {
    html! {
        @if let Some(t) = tag_value(ev, "title") { (title(&t)) }
        (words_and_media(ev, &ev.content, profiles, place, &media::tagged_assets(ev, false)))
    }
}

fn video(ev: &Event, profiles: &HashMap<PublicKey, Profile>, place: Place) -> Markup {
    let files = media::tagged_assets(ev, false);
    let playable = !files.is_empty() || !media::assets(ev).is_empty();
    html! {
        (kicker("Video"))
        @if let Some(t) = tag_value(ev, "title") { (title(&t)) }
        (words_and_media(ev, &ev.content, profiles, place, &files))
        // Shared only as a torrent, say: say so rather than show nothing.
        @if !playable { (meta("This video can't play here: it isn't shared as a file.")) }
    }
}

/// A file (NIP-94): its address and type are tags, the words a caption.
fn file(ev: &Event, profiles: &HashMap<PublicKey, Profile>, place: Place) -> Markup {
    let files: Vec<Asset> = media::file_asset(ev).into_iter().collect();
    html! {
        @if let Some(t) = tag_value(ev, "title") { (title(&t)) }
        (words_and_media(ev, &ev.content, profiles, place, &files))
        @if files.is_empty() { (meta("A file Satori can't show.")) }
    }
}

fn voice(ev: &Event, profiles: &HashMap<PublicKey, Profile>, place: Place) -> Markup {
    // NIP-A0: the words ARE the recording's address.
    let mut files = media::tagged_assets(ev, true);
    let url = ev.content.trim();
    if files.is_empty() && satori_core::media::is_safe_media_url(url) {
        files.push(Asset::Audio {
            url: url.to_string(),
        });
    }
    let text = if files.iter().any(|f| f.url() == url) {
        ""
    } else {
        ev.content.as_str()
    };
    html! {
        (kicker("Voice"))
        (words_and_media(ev, text, profiles, place, &files))
    }
}

fn podcast_card(ev: &Event, profiles: &HashMap<PublicKey, Profile>, place: Place) -> Markup {
    let Some(p) = podcast::parse(ev) else {
        return note(ev, profiles, place);
    };
    let mut files: Vec<Asset> = Vec::new();
    if let Some(url) = p
        .url
        .as_deref()
        .filter(|u| satori_core::media::is_safe_media_url(u))
    {
        files.push(Asset::Audio {
            url: url.to_string(),
        });
    }
    html! {
        (kicker("Podcast"))
        @if !p.title.is_empty() { (title(&p.title)) }
        (words_and_media(ev, &p.notes, profiles, place, &files))
    }
}

// --- code -----------------------------------------------------------------

fn code(ev: &Event, place: Place) -> Markup {
    let name = tag_value(ev, "name").or_else(|| tag_value(ev, "l"));
    let details: Vec<String> = ["description", "runtime", "license"]
        .iter()
        .filter_map(|k| tag_value(ev, k))
        .collect();
    let full = place == Place::Opened || ev.content.chars().count() <= CODE_SHOWN;
    let shown: String = if full {
        ev.content.clone()
    } else {
        let mut s: String = ev.content.chars().take(CODE_SHOWN).collect();
        s.push_str("\n…");
        s
    };
    html! {
        (kicker("Code"))
        @if let Some(n) = name { (title(&n)) }
        @if !details.is_empty() { (meta(&details.join(" · "))) }
        pre class="code" { code { (shown) } }
        @if !full { p class="card-meta" { a href=(link(ev)) { "See all of it" } } }
    }
}

// --- polls ----------------------------------------------------------------

fn poll_card(ev: &Event, profiles: &HashMap<PublicKey, Profile>, place: Place) -> Markup {
    let Some(p) = poll::parse(ev) else {
        return note(ev, profiles, place);
    };
    html! {
        (words_and_media(ev, &ev.content, profiles, place, &[]))
        @if place == Place::Embed {
            p class="card-meta" { a href=(link(ev)) { "Vote or see the results" } }
        } @else {
            // The ballot first; once in view the server swaps in what you
            // can do now (vote, or see the results if you have voted or
            // it has closed).
            (ballot(ev, &p, &[], true, None))
        }
    }
}

pub fn poll_dom_id(id: &EventId) -> String {
    format!("poll-{}", &id.to_hex()[..12])
}

fn now() -> u64 {
    Timestamp::now().as_secs()
}

/// The ballot: one choice or several, then Vote. `lazy` asks the server
/// for the poll's state once it's in view; `error` says why a vote
/// didn't go.
pub fn ballot(
    ev: &Event,
    p: &poll::PollData,
    picked: &[String],
    lazy: bool,
    error: Option<&str>,
) -> Markup {
    if p.ends_at.is_some_and(|end| end < now()) {
        return results(ev, p, &[], picked);
    }
    let id = poll_dom_id(&ev.id);
    let kind = if p.multiple { "checkbox" } else { "radio" };
    html! {
        div id=(id) class="poll"
            h-get=[lazy.then(|| format!("/e/{}/poll", note_id(&ev.id)))]
            h-trigger=[lazy.then_some("intersect once")] h-target=[lazy.then(|| format!("#{id}"))]
            h-swap=[lazy.then_some("outer")] h-push-url=[lazy.then_some("false")] {
            form method="post" action={ "/e/" (note_id(&ev.id)) "/vote" } h-target={ "#" (id) } h-swap="outer" {
                fieldset {
                    legend class="visually-hidden" { @if p.multiple { "Choose any" } @else { "Choose one" } }
                    @for (opt, label) in &p.options {
                        label class="poll-option" {
                            input type=(kind) name="option" value=(opt) checked[picked.contains(opt)] required[!p.multiple];
                            span { (label) }
                        }
                    }
                }
                div class="poll-foot" {
                    @if let Some(end) = p.ends_at { span class="card-meta" { "Closes " (render::date(Timestamp::from(end))) } }
                    button type="submit" { "Vote" }
                }
            }
            @if let Some(e) = error { p class="inline-error" role="alert" { (e) } }
        }
    }
}

/// The results: a bar per option, your choice marked.
pub fn results(
    ev: &Event,
    p: &poll::PollData,
    tally: &[(String, u32)],
    picked: &[String],
) -> Markup {
    let total: u32 = tally.iter().map(|(_, n)| n).sum();
    let closed = p.ends_at.is_some_and(|end| end < now());
    html! {
        div id=(poll_dom_id(&ev.id)) class="poll results" {
            @for (id, label) in &p.options {
                @let n = tally.iter().find(|(o, _)| o == id).map_or(0, |(_, n)| *n);
                @let pct = (n * 100).checked_div(total).unwrap_or(0);
                div class={ "poll-result" @if picked.contains(id) { " picked" } } {
                    // A progress bar, not a styled width: the page's CSP
                    // allows no inline styles.
                    progress class="poll-bar" max=(total.max(1)) value=(n) aria-hidden="true" {}
                    span class="poll-label" { (label) @if picked.contains(id) { span class="visually-hidden" { ", your vote" } " ✓" } }
                    span class="poll-count" { (pct) "%" }
                }
            }
            p class="card-meta" {
                (total) @if total == 1 { " vote" } @else { " votes" }
                @if closed { " · Closed" }
                @else if !picked.is_empty() { " · Your vote is in" }
            }
        }
    }
}

// --- zap goals ------------------------------------------------------------

fn goal_card(ev: &Event, profiles: &HashMap<PublicKey, Profile>, place: Place) -> Markup {
    let target = goal::parse(ev).map_or(0, |g| g.amount_msat / 1000);
    html! {
        (kicker("Zap goal"))
        (words_and_media(ev, &ev.content, profiles, place, &[]))
        div id={ "goal-" (&ev.id.to_hex()[..12]) } class="goal" h-get={ "/e/" (note_id(&ev.id)) "/goal" }
            h-trigger="intersect once" h-target={ "#goal-" (&ev.id.to_hex()[..12]) } h-swap="outer" h-push-url="false" {
            (goal_bar(ev, None))
            @if target == 0 { } @else { (meta(&format!("Goal: {} sats", group(target)))) }
        }
    }
}

/// The goal's track, filled to what's been raised.
pub fn goal_bar(ev: &Event, raised_msat: Option<u64>) -> Markup {
    let Some(g) = goal::parse(ev) else {
        return html! {};
    };
    let target = g.amount_msat.max(1);
    let raised = raised_msat.unwrap_or(0);
    let pct = (raised.min(target) * 100 / target) as u32;
    let closed = g.closed_at.is_some_and(|end| end < now());
    html! {
        progress class="goal-track" max=(target) value=(raised.min(target)) aria-label="Raised so far" { (pct) "%" }
        @if raised_msat.is_some() {
            (meta(&format!(
                "{} of {} sats raised{}",
                group(raised / 1000),
                group(g.amount_msat / 1000),
                if closed { " · Closed" } else { "" }
            )))
        }
    }
}

/// 21000 as "21,000".
fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

// --- highlights -----------------------------------------------------------

fn highlight_card(ev: &Event, profiles: &HashMap<PublicKey, Profile>) -> Markup {
    let mut h = highlight::parse(ev);
    // Passages are often taken from markdown: show its links as words.
    h.content = link_words(&h.content);
    h.context = h.context.as_deref().map(link_words);
    let comment = h
        .comment
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty());
    // When the context holds the passage, mark it in place.
    let marked = h
        .context
        .as_deref()
        .and_then(|c| c.find(&h.content).map(|at| (c, at)))
        .filter(|_| !h.content.is_empty());
    let names: Vec<String> = h
        .authors
        .iter()
        .filter_map(|a| PublicKey::from_hex(a).ok())
        .map(|pk| render::name(&pk, profiles))
        .collect();
    html! {
        @if let Some(c) = comment { div class="content" { (render::content(c, profiles)) } }
        blockquote class="highlight" {
            @match marked {
                Some((context, at)) => {
                    (context[..at].trim_start())
                    mark { (h.content) }
                    (context[at + h.content.len()..].trim_end())
                }
                None => { (h.content) }
            }
        }
        @if marked.is_none() {
            @if let Some(c) = h.context.as_deref().filter(|c| !c.is_empty()) { (meta(c)) }
        }
        @if !names.is_empty() { (meta(&format!("by {}", names.join(", ")))) }
        @match &h.source {
            Some(highlight::Source::Url(u)) if u.starts_with("https://") || u.starts_with("http://") => {
                p class="card-meta" { "From " a href=(u) target="_blank" rel="noopener noreferrer nofollow" { (short_url(u)) } }
            }
            Some(highlight::Source::Nostr(raw)) => {
                @if let Ok(id) = EventId::from_hex(raw) {
                    p class="card-meta" { a href={ "/e/" (note_id(&id)) } { "From a post" } }
                } @else if let Some(c) = comment::Ref::from_coordinate(raw).and_then(|r| match r {
                    comment::Ref::Address { kind, author, d } => Coordinate::new(Kind::from(kind), author).identifier(d).to_bech32().ok(),
                    _ => None,
                }) {
                    p class="card-meta" { a href={ "/a/" (c) } { "From an article" } }
                }
            }
            _ => {}
        }
    }
}

/// What the trust graph says about a person, as a chip's words (desktop
/// D41's vocabulary). Unknown says nothing: the graph declining to answer
/// is not a judgment.
pub fn trust_label(pk: &PublicKey) -> Option<&'static str> {
    use satori_core::wot::Verdict;
    match satori_core::wot::verdict(pk) {
        Verdict::Follow => Some("You follow"),
        Verdict::Trusted => Some("In your network"),
        Verdict::NotInNetwork => Some("Not in your network"),
        Verdict::SelfUser | Verdict::Unknown => None,
    }
}

/// The class that colors an attestation's status. The words say it too.
pub fn status_class(status: attestation::Status) -> &'static str {
    match status {
        attestation::Status::Valid => "att-valid",
        attestation::Status::Invalid => "att-invalid",
        attestation::Status::Verifying => "att-verifying",
        attestation::Status::Revoked | attestation::Status::Unknown => "att-quiet",
    }
}

/// The shield beside a status: a check, a cross, or a mark for "not
/// settled". Decoration: the words carry the status.
pub fn shield(status: attestation::Status) -> Markup {
    let inner = match status {
        attestation::Status::Valid => "M8.8 12l2.2 2.2 4.3-4.6",
        attestation::Status::Invalid | attestation::Status::Revoked => "M9.5 9.5l5 5M14.5 9.5l-5 5",
        attestation::Status::Verifying | attestation::Status::Unknown => "M12 8.5v4M12 15v.6",
    };
    html! {
        svg class="icon" viewBox="0 0 24 24" aria-hidden="true" {
            path d="M12 3l7 3v5c0 4.5-3 8.3-7 10-4-1.7-7-5.5-7-10V6z" {}
            path d=(inner) {}
        }
    }
}

/// A plain shield: the profile panel's mark.
pub fn shield_plain() -> Markup {
    html! {
        svg class="icon" viewBox="0 0 24 24" aria-hidden="true" {
            path d="M12 3l7 3v5c0 4.5-3 8.3-7 10-4-1.7-7-5.5-7-10V6z" {}
        }
    }
}

/// An attestation (#40, desktop D171): the issuer's stated status, whose
/// claim it is and where they sit in your network, the validity window,
/// what was attested (a quoted post, or the person), and the issuer's
/// reason. Satori checks nothing, and the card says so.
fn attestation_card(ev: &Event, profiles: &HashMap<PublicKey, Profile>, place: Place) -> Markup {
    let Some(a) = attestation::parse(ev) else {
        return meta("This attestation can't be read.");
    };
    let mine = satori_core::wot::verdict(&ev.pubkey) == satori_core::wot::Verdict::SelfUser;
    let claim = if mine {
        "Your claim. Satori hasn't checked it.".to_string()
    } else if profiles.contains_key(&ev.pubkey) {
        format!(
            "{}'s claim. Satori hasn't checked it.",
            render::name(&ev.pubkey, profiles)
        )
    } else {
        "Their claim. Satori hasn't checked it.".to_string()
    };
    let date = |t: u64| render::date(Timestamp::from(t));
    let window = match (a.valid_from, a.valid_to) {
        (Some(f), Some(t)) => Some(format!("Valid {} to {}", date(f), date(t))),
        (Some(f), None) => Some(format!("Valid from {}", date(f))),
        (None, Some(t)) => Some(format!("Valid until {}", date(t))),
        (None, None) => None,
    };
    html! {
        p class={ "att-status " (status_class(a.status)) } {
            (shield(a.status)) "Attestation: " (a.status.label())
        }
        p class="att-claim card-meta" {
            (claim)
            @if let Some(l) = trust_label(&ev.pubkey) { " " span class="trust-chip" { (l) } }
        }
        @if let Some(w) = window { (meta(&w)) }
        @match &a.target {
            Some(attestation::Target::Person(pk)) => {
                p class="att-person" { a href={ "/p/" (render::npub(pk)) } { "About " (render::name(pk, profiles)) } }
            }
            Some(t) => {
                @if let Some(bech) = t.bech32() {
                    @if place == Place::Embed {
                        @let page = if bech.starts_with("naddr1") { format!("/a/{bech}") } else { format!("/e/{bech}") };
                        p class="card-meta" { a href=(page) { "The attested post" } }
                    } @else {
                        (quote_slot(&bech))
                    }
                }
            }
            None => (meta("Names no post or person.")),
        }
        @if !a.note.is_empty() { div class="content" { (render::content(&a.note, profiles)) } }
    }
}

/// `[words](address)` as its words.
fn link_words(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let Some(close) = after.find("](") else { break };
        if after[..close].contains(']') {
            // A bracket that isn't a link: keep it and look on.
            out.push_str(&rest[..=open]);
            rest = after;
            continue;
        }
        let Some(end) = after[close + 2..].find(')') else {
            break;
        };
        out.push_str(&rest[..open]);
        out.push_str(&after[..close]);
        rest = &after[close + 2 + end + 1..];
    }
    out.push_str(rest);
    out
}

fn short_url(u: &str) -> String {
    u.trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_start_matches("www.")
        .chars()
        .take(48)
        .collect()
}

// --- articles, wiki pages, custom NIPs ---------------------------------------

/// "5 min read".
fn minutes(text: &str) -> String {
    format!("{} min read", article::reading_minutes(text).max(1))
}

fn article_card(ev: &Event, profiles: &HashMap<PublicKey, Profile>, place: Place) -> Markup {
    let Some(a) = article::parse(ev) else {
        return note(ev, profiles, place);
    };
    let cover = a
        .image
        .as_deref()
        .filter(|u| satori_core::media::is_safe_media_url(u))
        .map(|u| media::picture_url(u, &ev.pubkey));
    let topics = article::topics(ev);
    if place == Place::Opened {
        return html! {
            article class="reader" {
                @if let Some(c) = &cover { img class="reader-cover" src=(c) alt="" decoding="async"; }
                h2 class="reader-title" { (a.title) }
                @if !a.summary.is_empty() { p class="reader-summary" { (a.summary) } }
                p class="card-meta" {
                    @if let Some(at) = a.published_at { (render::date(Timestamp::from(at))) " · " }
                    (minutes(&ev.content))
                }
                (markdown::to_html(&ev.content, &ev.pubkey, profiles))
                @if !topics.is_empty() {
                    p class="topics" { @for t in &topics { a class="chip" href={ "/search?q=%23" (t) } { "#" (t) } } }
                }
            }
        };
    }
    let summary = if a.summary.is_empty() {
        let plain: String = ev.content.chars().take(200).collect();
        plain.replace(['#', '*', '_', '`', '>'], "")
    } else {
        a.summary.clone()
    };
    html! {
        a class="article-card" href=(link(ev)) {
            @if let Some(c) = &cover { img src=(c) alt="" loading="lazy" decoding="async"; }
            span class="article-text" {
                span class="card-title" { (a.title) }
                span class="article-summary" { (summary) }
                span class="card-meta" { (minutes(&ev.content)) }
            }
        }
    }
}

fn wiki_card(ev: &Event, profiles: &HashMap<PublicKey, Profile>, place: Place) -> Markup {
    let Some(w) = wiki::parse(ev) else {
        return note(ev, profiles, place);
    };
    let label = if w.topic.is_empty() {
        "Wiki".to_string()
    } else {
        format!("Wiki · {}", w.topic)
    };
    if place == Place::Opened {
        return html! {
            article class="reader" {
                (kicker(&label))
                h2 class="reader-title" { (w.title) }
                @if let Some(s) = &w.summary { p class="reader-summary" { (s) } }
                (markdown::asciidoc_to_html(&w.content, &ev.pubkey, profiles))
            }
        };
    }
    let summary = w.summary.clone().unwrap_or_else(|| {
        w.content
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('='))
            .unwrap_or_default()
            .chars()
            .take(200)
            .collect()
    });
    html! {
        a class="article-card" href=(link(ev)) {
            span class="article-text" {
                span class="kicker" { (label) }
                span class="card-title" { (w.title) }
                span class="article-summary" { (summary) }
            }
        }
    }
}

/// The kinds a custom NIP defines (its `k` tags).
fn defined_kinds(ev: &Event) -> Vec<String> {
    ev.tags
        .iter()
        .filter_map(|t| {
            let s = t.as_slice();
            (s.first().map(String::as_str) == Some("k"))
                .then(|| s.get(1).cloned())
                .flatten()
        })
        .filter(|k| k.parse::<u16>().is_ok())
        .collect()
}

fn custom_nip(ev: &Event, profiles: &HashMap<PublicKey, Profile>, place: Place) -> Markup {
    let name = tag_value(ev, "title").unwrap_or_else(|| "Untitled".to_string());
    let kinds = defined_kinds(ev);
    let chips = html! {
        @if !kinds.is_empty() {
            p class="topics" { @for k in &kinds { span class="chip" { "Kind " (k) } } }
        }
    };
    if place == Place::Opened {
        return html! {
            article class="reader" {
                (kicker("Custom NIP"))
                h2 class="reader-title" { (name) }
                (chips)
                (markdown::to_html(&ev.content, &ev.pubkey, profiles))
            }
        };
    }
    html! {
        a class="article-card" href=(link(ev)) {
            span class="article-text" {
                span class="kicker" { "Custom NIP" }
                span class="card-title" { (name) }
                span class="card-meta" { (minutes(&ev.content)) }
            }
        }
        (chips)
    }
}

// --- listings, repositories, events ------------------------------------------

fn classified_card(ev: &Event, profiles: &HashMap<PublicKey, Profile>, place: Place) -> Markup {
    let Some(c) = classified::parse(ev) else {
        return note(ev, profiles, place);
    };
    let line: Vec<&str> = [c.condition.as_deref(), c.location.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    let pictures: Vec<Asset> = c
        .images
        .iter()
        .filter(|u| satori_core::media::is_safe_media_url(u))
        .map(|u| Asset::Picture {
            url: u.clone(),
            dim: None,
            alt: None,
        })
        .collect();
    let text = if c.summary.is_empty() || place == Place::Opened {
        ev.content.as_str()
    } else {
        c.summary.as_str()
    };
    html! {
        div class="card-head" {
            (title(&c.title))
            @if c.status.as_deref() == Some("sold") { span class="chip sold" { "Sold" } }
        }
        @if let Some(p) = &c.price { p class="price" { (p) } }
        @if !line.is_empty() { (meta(&line.join(" · "))) }
        (words_and_media(ev, text, profiles, place, &pictures))
    }
}

fn repo_card(ev: &Event) -> Markup {
    let Some(r) = repo::parse(ev) else {
        return html! { p class="card-meta" { "A code repository." } };
    };
    html! {
        (kicker("Repository"))
        (title(&r.name))
        @if !r.description.is_empty() { p class="content" { (r.description) } }
        @for c in &r.clone { p class="clone" { code { (c) } } }
        @for w in r.web.iter().filter(|w| w.starts_with("https://") || w.starts_with("http://")).take(2) {
            p class="card-meta" { a href=(w) target="_blank" rel="noopener noreferrer nofollow" { (short_url(w)) } }
        }
        @if !r.maintainers.is_empty() {
            (meta(&match r.maintainers.len() { 1 => "1 maintainer".to_string(), n => format!("{n} maintainers") }))
        }
    }
}

fn calendar_card(ev: &Event, profiles: &HashMap<PublicKey, Profile>, place: Place) -> Markup {
    let Some(c) = calendar::parse(ev) else {
        return note(ev, profiles, place);
    };
    html! {
        (title(&c.title))
        p class="card-meta when" { (when(&c)) }
        @if let Some(l) = &c.location { p class="card-meta" { (l) } }
        @if !c.description.is_empty() { (words_and_media(ev, &c.description, profiles, place, &[])) }
        @if place != Place::Embed { (rsvp(ev, None, None)) }
    }
}

/// When an event happens. A date event (31922) is whole days; a timed
/// one (31923) shows UTC, as the server can't know the reader's zone.
fn when(c: &calendar::CalendarData) -> String {
    let at = |s: u64| {
        if c.is_dates() {
            render::date(Timestamp::from(s))
        } else {
            render::full_time(Timestamp::from(s))
        }
    };
    match c.shown_end() {
        Some(end) => format!("{} to {}", at(c.start), at(end)),
        None => at(c.start),
    }
}

pub fn rsvp_dom_id(id: &EventId) -> String {
    format!("rsvp-{}", &id.to_hex()[..12])
}

/// Going, Maybe, Can't go (NIP-52 RSVPs). `chosen` is the answer just
/// sent; the core doesn't remember earlier ones, so a page starts blank.
/// `error` says why an answer didn't go.
pub fn rsvp(ev: &Event, chosen: Option<&str>, error: Option<&str>) -> Markup {
    let id = rsvp_dom_id(&ev.id);
    html! {
        div id=(id) class="rsvp" {
            form method="post" action={ "/e/" (note_id(&ev.id)) "/rsvp" } h-target={ "#" (id) } h-swap="outer" {
                @for (status, label) in [("accepted", "Going"), ("tentative", "Maybe"), ("declined", "Can't go")] {
                    button type="submit" name="status" value=(status) class={ "chip-button" @if chosen == Some(status) { " on" } }
                        aria-pressed=(if chosen == Some(status) { "true" } else { "false" }) { (label) }
                }
            }
            @if let Some(e) = error { p class="inline-error" role="alert" { (e) } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_posts_are_found_once() {
        let a = "note1".to_string() + &"q".repeat(58);
        let text = format!("look nostr:{a}, and (nostr:{a}) and nostr:npub1xyz");
        assert_eq!(quoted(&text), vec![a]);
    }

    #[test]
    fn markdown_links_become_their_words() {
        assert_eq!(
            link_words("see [the post](https://x.example/a_(b)) and [x] then [y](z)."),
            "see the post) and [x] then y."
        );
        assert_eq!(link_words("no links"), "no links");
    }

    #[test]
    fn big_numbers_group() {
        assert_eq!(group(0), "0");
        assert_eq!(group(999), "999");
        assert_eq!(group(21000), "21,000");
        assert_eq!(group(1234567), "1,234,567");
    }
}
