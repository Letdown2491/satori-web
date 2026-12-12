//! The composer: a new post, a reply or a quote, sent now or later
//! (design.md, Posts; #7). It's a plain form first. With JavaScript, typing
//! `@` or `:` offers people and emoji through helm.js's `h-combobox` and
//! `h-insert`, and the status line under the form follows the post through
//! its undo window.
//!
//! Times are relative ("in 2 hours"): a browser's date field has no time
//! zone, and without app JavaScript the server can't learn the reader's.

use std::time::{Duration, Instant};

use crate::form::Form;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::manager::PublishEvent;
use serde::Deserialize;

use crate::pages::post::{self, Place};
use crate::render;
use crate::shell::{self, Nav};
use crate::signer::{self, Outcome};
use crate::state::{App, Flash, Held, Shared};

/// How long finding the post being replied to or quoted may take.
const FIND_POST: Duration = Duration::from_secs(4);

#[derive(Deserialize, Default)]
pub struct ComposeQuery {
    /// The post to reply to or quote: `note`, `nevent` or hex.
    reply: Option<String>,
    quote: Option<String>,
}

pub async fn page(State(app): State<Shared>, Query(q): Query<ComposeQuery>) -> Response {
    let reply = find(&app, q.reply.as_deref()).await;
    let quote = find(&app, q.quote.as_deref()).await;
    let missing = (q.reply.is_some() && reply.is_none()) || (q.quote.is_some() && quote.is_none());
    let title = if reply.is_some() {
        "Reply"
    } else if quote.is_some() {
        "Quote"
    } else {
        "New post"
    };
    let mut profiles = std::collections::HashMap::new();
    for ev in reply.iter().chain(quote.iter()) {
        if let Some(p) = app.core.profile_of(&ev.pubkey) {
            profiles.insert(ev.pubkey, p);
        }
    }
    // The quoted post shows under the text, as it will read when posted.
    let quoted = quote.as_ref().map(|ev| {
        html! { div class="compose-context quoted" aria-label="Quoting" { (post::card(ev, &profiles, Place::Thread, None)) } }
    });
    let body = html! {
        @if missing {
            p class="notice error" role="alert" { "Couldn't find that post. It may have been deleted, or no relay has it." }
        }
        @if let Some(ev) = &reply {
            div class="compose-context" { (post::card(ev, &profiles, Place::Thread, None)) }
        }
        (form(reply.as_ref(), quote.as_ref(), quoted, None))
        // Scheduled posts belong to a new post; a reply stays on its post.
        @if reply.is_none() && quote.is_none() { (scheduled_list(&app)) }
    };
    let nav = if reply.is_none() && quote.is_none() {
        Nav::NewPost
    } else {
        Nav::None
    };
    shell::page(&app, title, nav, body)
}

pub async fn find(app: &App, id: Option<&str>) -> Option<Event> {
    let id = post::parse_event_id(id?)?;
    let mut rx = app.core.note_by_id(id);
    tokio::time::timeout(FIND_POST, rx.recv())
        .await
        .ok()
        .flatten()
        .flatten()
}

fn form(
    reply: Option<&Event>,
    quote: Option<&Event>,
    quoted: Option<Markup>,
    status: Option<Markup>,
) -> Markup {
    let placeholder = match (reply, quote) {
        (Some(_), _) => "Write your reply",
        (_, Some(_)) => "Add your thoughts",
        _ => "What's on your mind?",
    };
    html! {
        form id="compose" class="compose" method="post" action="/post" h-target="#compose-status" h-swap="outer" {
            input type="hidden" name="draft" value=(new_draft());
            @if let Some(ev) = reply { input type="hidden" name="reply" value=(ev.id.to_hex()); }
            @if let Some(ev) = quote { input type="hidden" name="quote" value=(ev.id.to_hex()); }
            label class="visually-hidden" for="content" { (placeholder) }
            div class="compose-field" {
                textarea id="content" name="content" rows="6" placeholder=(placeholder)
                    h-get="/compose/suggest" h-trigger="input debounce:120ms" h-target="#suggest" h-swap="inner"
                    h-include="#content" h-selection="" h-busy="false" h-combobox="#suggest"
                    aria-autocomplete="list" aria-controls="suggest" {}
                ul id="suggest" class="suggest" role="listbox" aria-label="Suggestions" {}
            }
            (attachments_region(&[], None, false))
            @if let Some(q) = quoted { (q) }
            details class="schedule" {
                summary { "Schedule" }
                div class="schedule-fields" {
                    label for="in_amount" { "Post in" }
                    input id="in_amount" type="number" name="in_amount" min="1" max="999" inputmode="numeric";
                    select name="in_unit" aria-label="Unit" {
                        option value="minutes" { "minutes" }
                        option value="hours" selected { "hours" }
                        option value="days" { "days" }
                    }
                    button type="submit" name="when" value="later" h-reset { "Schedule" }
                }
            }
            div class="compose-actions" {
                button type="submit" name="when" value="now" class="primary" h-reset { @if reply.is_some() { "Reply" } @else { "Post" } }
            }
        }
        (status.unwrap_or_else(|| html! { div id="compose-status" {} }))
    }
}

#[derive(Deserialize)]
pub struct PostForm {
    content: String,
    #[serde(default)]
    draft: String,
    reply: Option<String>,
    quote: Option<String>,
    when: Option<String>,
    in_amount: Option<String>,
    in_unit: Option<String>,
}

/// Post, reply or quote; or schedule it.
pub async fn submit(
    State(app): State<Shared>,
    headers: HeaderMap,
    Form(f): Form<PostForm>,
) -> Response {
    let helm = shell::is_helm_request(&headers);
    let attached = app
        .attachments
        .lock()
        .unwrap()
        .get(&f.draft)
        .cloned()
        .unwrap_or_default();
    let content = with_media(f.content.trim(), &attached);
    if content.is_empty() {
        return answer(&app, helm, Status::Problem("Write something first.".into()));
    }
    let imetas: Vec<Vec<String>> = attached.iter().map(|a| a.imeta.clone()).collect();
    let draft = f.draft.clone();
    // Sent with this post, so they leave the form; a failure puts them back.
    let take = |app: &App| app.attachments.lock().unwrap().remove(&draft);
    let reply = find(&app, f.reply.as_deref()).await;
    let quote = find(&app, f.quote.as_deref()).await;
    if (f.reply.is_some() && reply.is_none()) || (f.quote.is_some() && quote.is_none()) {
        return answer(
            &app,
            helm,
            Status::Problem("Couldn't find the post this answers, so nothing was sent.".into()),
        );
    }
    let mentions = mentioned(&content);
    if f.when.as_deref() == Some("later") {
        let Some(delay) = delay(f.in_amount.as_deref(), f.in_unit.as_deref()) else {
            return answer(
                &app,
                helm,
                Status::Problem("Say how long to wait, from 1 minute to 999 days.".into()),
            );
        };
        let at = Timestamp::now().as_secs() + delay.as_secs();
        take(&app);
        let rx = app.core.schedule_note(
            String::new(),
            content,
            reply,
            mentions,
            quote,
            imetas,
            satori_core::manager::PostKind::Note,
            at,
        );
        let render: signer::Render = Box::new(move |app, outcome| match outcome {
            Outcome::Scheduled { at } => answer_draft(app, helm, Status::Scheduled(at), &draft),
            Outcome::Failed(e) => answer_keeping(
                draft,
                attached,
                app,
                helm,
                Status::Problem(format!("Couldn't schedule it. {e}")),
            ),
            _ => answer(
                app,
                helm,
                Status::Problem("Still scheduling. Check the list below in a moment.".into()),
            ),
        });
        return signer::schedule(&app, rx, render).await;
    }
    take(&app);
    let rx = app.core.post_note(content, reply, mentions, quote, imetas);
    let render: signer::Render = Box::new(move |app, outcome| {
        let status = match outcome {
            Outcome::Held {
                token,
                hold_secs,
                rx,
            } => {
                let sends_at = Instant::now() + Duration::from_secs(hold_secs);
                app.held
                    .lock()
                    .unwrap()
                    .insert(token, Held { rx, sends_at });
                Status::Held(token, hold_secs)
            }
            Outcome::Done => Status::Posted,
            Outcome::Failed(e) => {
                return answer_keeping(draft, attached, app, helm, Status::Failed(e));
            }
            Outcome::Undone => Status::Undone,
            Outcome::Slow | Outcome::Scheduled { .. } | Outcome::Uploaded { .. } => {
                Status::Problem("Still sending. It will finish in the background.".into())
            }
        };
        answer_draft(app, helm, status, &draft)
    });
    signer::publish(&app, rx, render).await
}

/// A file attached to a post being written.
#[derive(Clone)]
pub struct Attachment {
    pub url: String,
    /// The NIP-92 tag, element 0 = "imeta".
    pub imeta: Vec<String>,
}

impl Attachment {
    fn is_video(&self) -> bool {
        self.imeta.iter().any(|e| e.starts_with("m video/"))
    }
}

/// A compose form's own key for its attachments.
fn new_draft() -> String {
    let b: [u8; 12] = rand::random();
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The post's words with each attachment's address, as NIP-92 asks: the
/// tag describes a link the text carries. One already written stays put.
fn with_media(text: &str, attached: &[Attachment]) -> String {
    let mut out = text.to_owned();
    for a in attached {
        if !out.contains(&a.url) {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&a.url);
        }
    }
    out
}

/// `answer`, after a post that didn't go: its attachments go back to the
/// form, which shows them again.
fn answer_keeping(
    draft: String,
    attached: Vec<Attachment>,
    app: &App,
    helm: bool,
    status: Status,
) -> Response {
    if !attached.is_empty() {
        app.attachments
            .lock()
            .unwrap()
            .insert(draft.clone(), attached);
    }
    answer_draft(app, helm, status, &draft)
}

/// `answer` for the composer: the attachments part comes along, emptied
/// once the post is on its way, or with them back after a failure.
fn answer_draft(app: &App, helm: bool, status: Status, draft: &str) -> Response {
    if !helm {
        return answer(app, helm, status);
    }
    let attached = app
        .attachments
        .lock()
        .unwrap()
        .get(draft)
        .cloned()
        .unwrap_or_default();
    shell::fragment(html! {
        (status_line(&status))
        (attachments_region(&attached, None, true))
    })
}

/// The files attached so far, the field to pick another, and Attach.
/// Attach and Remove post the compose form to their own routes and
/// replace only this part, so the words stay as they are; the file field
/// comes back empty.
fn attachments_region(attached: &[Attachment], error: Option<&str>, oob: bool) -> Markup {
    html! {
        div id="attachments" class="attachments" h-oob=[oob.then_some("outer")] {
            @if !attached.is_empty() {
                ul class="attached" {
                    @for a in attached {
                        li {
                            @if a.is_video() {
                                span class="attached-video" { "Video" }
                            } @else {
                                img src=(render::img_url(&a.url, true)) alt="";
                            }
                            button type="submit" class="quiet" formaction="/upload/remove" name="remove" value=(a.url)
                                h-target="#attachments" h-swap="outer" aria-label="Remove this attachment" { "Remove" }
                        }
                    }
                }
            }
            // With JavaScript, choosing a file sends it at once and the
            // field hides behind its label; without, the plain field and
            // Attach do it (the `scripting` media query picks, in CSS).
            div class="attach" {
                input id="attach-file" type="file" name="file" accept="image/*,video/*"
                    h-post="/upload" h-trigger="change" h-include="#attach-file, #compose input[name=draft]"
                    h-target="#attachments" h-swap="outer" h-indicator="#attachments";
                label for="attach-file" class="attach-pick" {
                    (crate::shell::icon(crate::shell::Icon::Image))
                    span class="attach-idle" { "Add a picture or video" }
                    span class="attach-busy" { "Uploading" }
                }
                button type="submit" class="attach-send" formaction="/upload" formenctype="multipart/form-data"
                    h-target="#attachments" h-swap="outer" { "Attach" }
            }
            @if let Some(e) = error { p class="inline-error" role="alert" { (e) } }
        }
    }
}

/// The attachments part, placed: an upload's answer may come back through
/// the signer, whose own placement is gone.
fn attachments_answer(app: &App, helm: bool, draft: &str, error: Option<&str>) -> Response {
    if !helm {
        if let Some(e) = error {
            app.flash(Flash::Error(e.to_owned()));
        }
        return Redirect::to("/new").into_response();
    }
    let attached = app
        .attachments
        .lock()
        .unwrap()
        .get(draft)
        .cloned()
        .unwrap_or_default();
    let mut res = shell::fragment(attachments_region(&attached, error, false));
    let h = res.headers_mut();
    h.insert(
        "H-Retarget",
        axum::http::HeaderValue::from_static("#attachments"),
    );
    h.insert("H-Reswap", axum::http::HeaderValue::from_static("outer"));
    res
}

/// Drafts with attachments kept at once; the oldest goes past this.
const KEPT_DRAFTS: usize = 20;

/// POST /upload: send the chosen file to your media server (Blossom) and
/// attach it to the post being written.
pub async fn upload(
    State(app): State<Shared>,
    headers: HeaderMap,
    mut mp: axum::extract::Multipart,
) -> Response {
    let helm = shell::is_helm_request(&headers);
    let mut draft = String::new();
    let mut file: Option<(Vec<u8>, String)> = None;
    while let Ok(Some(field)) = mp.next_field().await {
        match field.name() {
            Some("draft") => draft = field.text().await.unwrap_or_default(),
            Some("file") if field.file_name().is_some_and(|n| !n.is_empty()) => {
                let ct = field
                    .content_type()
                    .unwrap_or("application/octet-stream")
                    .to_owned();
                if let Ok(bytes) = field.bytes().await {
                    file = Some((bytes.to_vec(), ct));
                }
            }
            _ => {}
        }
    }
    let Some((bytes, ct)) = file.filter(|(b, _)| !b.is_empty()) else {
        return attachments_answer(&app, helm, &draft, Some("Choose a picture or video first."));
    };
    if !(ct.starts_with("image/") || ct.starts_with("video/")) {
        return attachments_answer(
            &app,
            helm,
            &draft,
            Some("Only pictures and videos can be attached."),
        );
    }
    let rx = app.core.blossom_upload(bytes, ct);
    let render: signer::Render = Box::new(move |app, outcome| match outcome {
        Outcome::Uploaded { url, imeta } => {
            {
                let mut all = app.attachments.lock().unwrap();
                if all.len() >= KEPT_DRAFTS
                    && !all.contains_key(&draft)
                    && let Some(k) = all.keys().next().cloned()
                {
                    all.remove(&k);
                }
                all.entry(draft.clone())
                    .or_default()
                    .push(Attachment { url, imeta });
            }
            attachments_answer(app, helm, &draft, None)
        }
        Outcome::Failed(e) => {
            attachments_answer(app, helm, &draft, Some(&format!("Couldn't upload it. {e}")))
        }
        _ => attachments_answer(
            app,
            helm,
            &draft,
            Some("Your media server is slow. Try attaching it again in a moment."),
        ),
    });
    signer::publish(&app, rx, render).await
}

#[derive(Deserialize)]
pub struct RemoveForm {
    #[serde(default)]
    draft: String,
    remove: String,
}

/// POST /upload/remove: take an attachment off the post. The file stays
/// on your media server.
pub async fn remove_attachment(
    State(app): State<Shared>,
    headers: HeaderMap,
    Form(f): Form<RemoveForm>,
) -> Response {
    if let Some(list) = app.attachments.lock().unwrap().get_mut(&f.draft) {
        list.retain(|a| a.url != f.remove);
    }
    attachments_answer(&app, shell::is_helm_request(&headers), &f.draft, None)
}

/// "in 2 hours" as a duration, within 1 minute and 999 days.
fn delay(amount: Option<&str>, unit: Option<&str>) -> Option<Duration> {
    let n: u64 = amount?
        .trim()
        .parse()
        .ok()
        .filter(|n| (1..=999).contains(n))?;
    let unit = match unit? {
        "minutes" => 60,
        "hours" => 3600,
        "days" => 86400,
        _ => return None,
    };
    Some(Duration::from_secs(n * unit))
}

/// The people a post names with `nostr:npub…` or `nostr:nprofile…`, for
/// its `p` tags (NIP-27).
pub fn mentioned(content: &str) -> Vec<PublicKey> {
    let mut out: Vec<PublicKey> = Vec::new();
    for word in
        content.split(|c: char| c.is_whitespace() || "()[],.!?;:'\"".contains(c) && c != ':')
    {
        let Some(id) = word.strip_prefix("nostr:") else {
            continue;
        };
        let id = id.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
        let pk = PublicKey::from_bech32(id)
            .ok()
            .or_else(|| Nip19Profile::from_bech32(id).ok().map(|p| p.public_key));
        if let Some(pk) = pk
            && !out.contains(&pk)
        {
            out.push(pk);
        }
    }
    out
}

/// Where a post is, as the status line under the form says it.
pub enum Status {
    Held(u64, u64),
    Posted,
    Failed(String),
    Undone,
    TooLate,
    Scheduled(u64),
    Problem(String),
}

/// Where a held post's status shows: under the composer, or as the
/// toast for an action on a post (a repost, a comment).
#[derive(Clone, Copy, PartialEq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum At {
    #[default]
    Compose,
    Toast,
    Comment,
}

impl At {
    fn is_toast(self) -> bool {
        self != At::Compose
    }

    /// The words while it waits, once it's sent, and as a flash.
    fn words(self) -> (&'static str, &'static str, &'static str) {
        match self {
            At::Compose => (
                "Posting in ",
                "Posted.",
                "Posting. It goes out in a few seconds.",
            ),
            At::Toast => (
                "Reposting in ",
                "Reposted.",
                "Reposting. It goes out in a few seconds.",
            ),
            At::Comment => (
                "Commenting in ",
                "Commented.",
                "Commenting. It goes out in a few seconds.",
            ),
        }
    }
}

#[derive(Deserialize, Default)]
pub struct AtQuery {
    #[serde(default, rename = "in")]
    at: At,
}

pub fn status_line(s: &Status) -> Markup {
    status_at(s, At::Compose)
}

pub fn status_at(s: &Status, at: At) -> Markup {
    let (id, target, query) = match at {
        At::Compose => ("compose-status", "#compose-status", ""),
        At::Toast => ("toast", "#toast", "?in=toast"),
        At::Comment => ("toast", "#toast", "?in=comment"),
    };
    let (sending, sent, _) = at.words();
    // A toast's last word clears itself after a moment.
    let clears = at.is_toast();
    let base = if at.is_toast() {
        "toast note-toast"
    } else {
        "notice"
    };
    match s {
        Status::Held(token, secs) => html! {
            // Checks back each second until it goes out.
            div id=(id) class=(base) role="status"
                h-get={ "/post/" (token) (query) } h-trigger="every 1s" h-target=(target) h-swap="outer" {
                @if *secs == 0 {
                    "Sending…"
                } @else {
                    (sending) (secs) @if *secs == 1 { " second." } @else { " seconds." }
                    form method="post" action={ "/undo/" (token) (query) } h-target=(target) h-swap="outer" {
                        button class="quiet" { "Undo" }
                    }
                }
                noscript { " " a href={ "/post/" (token) (query) } { "Check" } }
            }
        },
        _ => {
            let (tone, role, text) = match s {
                Status::Posted => ("ok", "status", sent.to_string()),
                Status::Failed(e) => (
                    "error",
                    "alert",
                    format!("That didn't go through. {e} Satori keeps it and will try again."),
                ),
                Status::Undone => ("", "status", "Undone. Nothing was sent.".to_string()),
                Status::TooLate => (
                    "",
                    "status",
                    "Too late to undo: it was already sent.".to_string(),
                ),
                Status::Scheduled(t) => (
                    "ok",
                    "status",
                    format!("Scheduled. It goes out {}.", until(*t)),
                ),
                Status::Problem(m) => ("error", "alert", m.clone()),
                Status::Held(..) => unreachable!(),
            };
            html! {
                @if clears {
                    div id=(id) class={ (base) " " (tone) } role=(role)
                        h-get="/toast" h-trigger="load delay:4s" h-target="#toast" h-swap="outer" { (text) }
                } @else {
                    div id=(id) class={ (base) " " (tone) } role=(role) { (text) }
                }
            }
        }
    }
}

/// An empty toast: what a finished toast clears itself to.
pub async fn toast_clear() -> Response {
    shell::fragment(
        html! { div id="toast" class="toast note-toast" role="status" aria-live="polite" {} },
    )
}

/// The answer to a post or a status check: the status line for helm.js,
/// or the composer page with it for a plain form.
fn answer(app: &App, helm: bool, status: Status) -> Response {
    if helm {
        return shell::fragment(status_line(&status));
    }
    // A failed plain submit keeps its page; anything else starts afresh.
    let body = html! {
        (form(None, None, None, Some(status_line(&status))))
        (scheduled_list(app))
    };
    shell::page(app, "New post", Nav::NewPost, body)
}

/// `answer`, for either place a held post shows. Without JavaScript a
/// toast's news goes to the top of the home page.
fn answer_at(app: &App, helm: bool, status: Status, at: At) -> Response {
    match (at, helm) {
        (At::Compose, _) => answer(app, helm, status),
        (_, true) => shell::fragment(status_at(&status, at)),
        (_, false) => {
            let (_, sent, held) = at.words();
            let flash = match &status {
                Status::Held(..) => Flash::Ok(held.into()),
                Status::Posted => Flash::Ok(sent.into()),
                Status::Undone => Flash::Ok("Undone. Nothing was sent.".into()),
                Status::TooLate => Flash::Ok("Too late to undo: it was already sent.".into()),
                Status::Failed(e) | Status::Problem(e) => {
                    Flash::Error(format!("That didn't go through. {e}"))
                }
                Status::Scheduled(_) => Flash::Ok("Scheduled.".into()),
            };
            app.flash(flash);
            Redirect::to("/").into_response()
        }
    }
}

/// The status line's check: how the held post is doing.
pub async fn status(
    State(app): State<Shared>,
    Path(token): Path<u64>,
    Query(q): Query<AtQuery>,
    headers: HeaderMap,
) -> Response {
    let helm = shell::is_helm_request(&headers);
    let status = {
        let mut held = app.held.lock().unwrap();
        match held.get_mut(&token) {
            None => Status::Posted,
            Some(h) => match h.rx.try_recv() {
                Ok(PublishEvent::Committed { .. }) => {
                    held.remove(&token);
                    Status::Posted
                }
                Ok(PublishEvent::Failed { error, .. }) => {
                    held.remove(&token);
                    Status::Failed(error)
                }
                Ok(PublishEvent::Undone { .. }) => {
                    held.remove(&token);
                    Status::Undone
                }
                _ => {
                    let left = h
                        .sends_at
                        .saturating_duration_since(Instant::now())
                        .as_secs();
                    // Still held; at 0 it is sending, and the line says so.
                    Status::Held(token, left)
                }
            },
        }
    };
    if !matches!(status, Status::Held(..)) {
        app.held_reposts.lock().unwrap().retain(|_, t| *t != token);
    }
    answer_at(&app, helm, status, q.at)
}

/// Undo a post in its window, and say truthfully whether it was in time.
pub async fn undo(
    State(app): State<Shared>,
    Path(token): Path<u64>,
    Query(q): Query<AtQuery>,
    headers: HeaderMap,
) -> Response {
    let helm = shell::is_helm_request(&headers);
    let held = app.held.lock().unwrap().remove(&token);
    app.core.undo(token);
    let status = match held {
        None => Status::TooLate,
        Some(mut h) => match tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match h.rx.recv().await {
                    Some(PublishEvent::Undone { .. }) => return Status::Undone,
                    Some(PublishEvent::Committed { .. }) => return Status::TooLate,
                    Some(PublishEvent::Failed { error, .. }) => return Status::Failed(error),
                    Some(_) => continue,
                    None => return Status::TooLate,
                }
            }
        })
        .await
        {
            Ok(s) => s,
            Err(_) => {
                Status::Problem("Couldn't tell whether it was in time. Check your profile.".into())
            }
        },
    };
    if !matches!(status, Status::Held(..)) {
        app.held_reposts.lock().unwrap().retain(|_, t| *t != token);
    }
    answer_at(&app, helm, status, q.at)
}

fn scheduled_list(app: &App) -> Markup {
    let posts = app.core.scheduled_list();
    html! {
        @if !posts.is_empty() {
            section class="scheduled" aria-label="Scheduled posts" {
                h2 class="section-label" { "Scheduled" }
                @for p in &posts {
                    div class="scheduled-post" {
                        div {
                            p class="scheduled-text" { (p.event.content.chars().take(140).collect::<String>()) }
                            p class="scheduled-when" { "Goes out " (until(p.scheduled_at)) "." }
                        }
                        form method="post" action={ "/scheduled/" (p.token) "/cancel" } {
                            button class="quiet" { "Cancel" }
                        }
                    }
                }
            }
        }
    }
}

/// "in 2 hours", "in 3 days", "in a minute".
fn until(at: u64) -> String {
    let left = at.saturating_sub(Timestamp::now().as_secs());
    let (n, unit) = match left {
        0..=89 => return "in a minute".into(),
        90..=5399 => (left.div_ceil(60), "minute"),
        5400..=129_599 => ((left + 1800) / 3600, "hour"),
        _ => ((left + 43_200) / 86_400, "day"),
    };
    format!("in {n} {unit}{}", if n == 1 { "" } else { "s" })
}

/// Cancel a scheduled post, then show the composer again.
pub async fn cancel_scheduled(State(app): State<Shared>, Path(token): Path<String>) -> Response {
    if app.core.scheduled_cancel(&token) {
        app.flash(Flash::Ok("Cancelled. It won't be posted.".into()));
    } else {
        app.flash(Flash::Error(
            "Couldn't cancel it. It may already have gone out.".into(),
        ));
    }
    shell::whole_page(Redirect::to("/new").into_response(), "/new")
}

#[derive(Deserialize)]
pub struct SuggestQuery {
    #[serde(default)]
    content: String,
}

/// Completion for the word at the cursor: people for `@name`, emoji for
/// `:name`. helm.js sends the cursor as `H-Selection-Start`, counted in
/// UTF-16 units as browsers count.
pub async fn suggest(
    State(app): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<SuggestQuery>,
) -> Response {
    let cursor = headers
        .get("h-selection-start")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(usize::MAX);
    let before = before_cursor(&q.content, cursor);
    let word = before.rsplit(char::is_whitespace).next().unwrap_or("");
    let options = if let Some(name) = word.strip_prefix('@').filter(|n| !n.is_empty()) {
        app.core
            .mention_candidates(name)
            .into_iter()
            .take(6)
            .filter_map(|p| {
                let npub = p.pubkey.to_bech32().ok()?;
                Some(html! {
                    li role="option" id={ "suggest-" (npub) } h-insert={ "nostr:" (npub) " " }
                        h-insert-target="#content" h-insert-replace="@[^\\s@]*$" {
                        (render::avatar(Some(&p.pubkey), Some(&p), "sm"))
                        span class="suggest-name" { (p.display()) }
                    }
                })
            })
            .collect::<Vec<_>>()
    } else if let Some(name) = word.strip_prefix(':').filter(|n| n.chars().count() >= 2) {
        satori_core::emoji::candidates(name)
            .into_iter()
            .take(8)
            .map(|e| {
                html! {
                    li role="option" id={ "suggest-" (e.name) } h-insert=(e.char)
                        h-insert-target="#content" h-insert-replace=":[^\\s:]*$" {
                        span class="suggest-emoji" aria-hidden="true" { (e.char) }
                        span class="suggest-name" { ":" (e.name) ":" }
                    }
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    shell::fragment(html! { @for o in &options { (o) } })
}

/// The text before a cursor given in UTF-16 units.
fn before_cursor(text: &str, cursor: usize) -> &str {
    let mut units = 0;
    for (i, c) in text.char_indices() {
        if units >= cursor {
            return &text[..i];
        }
        units += c.len_utf16();
    }
    text
}

#[cfg(test)]
mod tests {

    fn attachment(url: &str) -> Attachment {
        Attachment {
            url: url.into(),
            imeta: vec!["imeta".into(), format!("url {url}")],
        }
    }

    #[test]
    fn attachments_join_the_words_once() {
        let a = attachment("https://b.example/1.png");
        let b = attachment("https://b.example/2.mp4");
        assert_eq!(
            with_media("look", &[a.clone(), b.clone()]),
            "look\nhttps://b.example/1.png\nhttps://b.example/2.mp4"
        );
        assert_eq!(
            with_media("https://b.example/1.png first", std::slice::from_ref(&a)),
            "https://b.example/1.png first",
            "an address already written stays where it is"
        );
        assert_eq!(
            with_media("", &[a]),
            "https://b.example/1.png",
            "a picture alone is a post"
        );
    }

    use super::*;

    #[test]
    fn the_cursor_counts_in_utf16_units() {
        // 😂 is two UTF-16 units: a cursor after it and the space is 3.
        assert_eq!(before_cursor("😂 @al and more", 6), "😂 @al");
        assert_eq!(before_cursor("abc", 99), "abc");
        assert_eq!(before_cursor("abc", 0), "");
    }

    #[test]
    fn mentions_become_p_tags_once() {
        let pk = Keys::generate().public_key();
        let npub = pk.to_bech32().unwrap();
        let text = format!("hi nostr:{npub}, and again (nostr:{npub}). not npub {npub}");
        assert_eq!(mentioned(&text), vec![pk]);
    }

    #[test]
    fn schedules_are_relative_and_bounded() {
        assert_eq!(
            delay(Some("2"), Some("hours")),
            Some(Duration::from_secs(7200))
        );
        assert_eq!(delay(Some("0"), Some("hours")), None);
        assert_eq!(delay(Some("1000"), Some("days")), None);
        assert_eq!(delay(Some("5"), Some("weeks")), None);
        assert_eq!(delay(None, Some("hours")), None);
    }

    #[test]
    fn times_read_as_from_now() {
        let now = Timestamp::now().as_secs();
        assert_eq!(until(now + 30), "in a minute");
        assert_eq!(until(now + 600), "in 10 minutes");
        assert_eq!(until(now + 7200), "in 2 hours");
        assert_eq!(until(now + 3 * 86400), "in 3 days");
    }
}
