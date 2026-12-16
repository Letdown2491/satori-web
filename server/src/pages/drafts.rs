//! Drafts (#16): what you don't post is kept, and syncs encrypted as
//! NIP-37 wraps, the core's draft box doing both (as desktop's Drafts).
//!
//! The composer saves to this server as you type: a hidden helm.js
//! element posts the form two seconds after you stop. That save is local
//! and needs no signer. Syncing does (each wrap is encrypted to you), so
//! it runs when you press Save draft, open Drafts, or delete one, never
//! per keystroke: an extension may ask you about every request.
//!
//! Without JavaScript, Save draft is an ordinary button.

use std::sync::atomic::Ordering;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use nostr::prelude::*;
use satori_core::draft_box::DraftRow;
use satori_core::nip::nip37::{self, Shape};
use serde::Deserialize;

use crate::form::Form;
use crate::pages::compose::{self, Attachment};
use crate::render;
use crate::shell::{self, Nav};
use crate::state::{App, Flash, Shared};

/// The composer's draft as the core keeps it.
pub fn form_of(
    app: &App,
    text: &str,
    reply: Option<&Event>,
    quote: Option<&Event>,
    attached: &[Attachment],
    fields: &compose::Fields,
) -> nip37::Form {
    let (shape, context) = app.core.draft_context(reply, quote);
    // A reply or quote is a post; a new post keeps its tab.
    let shape = if fields.tab == compose::Tab::Post || reply.is_some() || quote.is_some() {
        shape
    } else {
        fields.tab.shape()
    };
    let media = matches!(shape, Shape::Note | Shape::Photo | Shape::Video);
    nip37::Form {
        shape,
        text: text.to_string(),
        title: fields.title.clone(),
        summary: fields.summary.clone(),
        image: fields.image.clone(),
        topics: fields.topic_list(),
        identifier: fields.identifier.clone(),
        options: if shape == Shape::Poll {
            fields.option_list()
        } else {
            Vec::new()
        },
        multi: shape == Shape::Poll && fields.multi,
        mentions: compose::mentioned(text),
        imetas: if media {
            attached.iter().map(|a| a.imeta.clone()).collect()
        } else {
            Vec::new()
        },
        context,
    }
}

/// The newest draft a blank composer could hold, for its "Resume draft":
/// one replying to and quoting the same posts, already decrypted, and
/// one this composer can open (desktop's find_resume).
pub fn resume(app: &App, reply: Option<&Event>, quote: Option<&Event>) -> Option<u64> {
    let reply = reply.map(|r| r.id.to_hex());
    let quote = quote.map(|q| q.id);
    app.core.draft_rows().into_iter().find_map(|row| {
        let form = row.inner?.form().ok()?;
        let to = form.reply().map(|r| r.value());
        (editable(&form) && to == reply && form.quote() == quote && !form.is_blank())
            .then_some(row.handle)
    })
}

/// The composer's hidden field naming its draft, once it has one.
pub fn handle_field(saved: Option<u64>, oob: bool) -> Markup {
    html! {
        input type="hidden" id="draft-handle" name="saved" value=[saved]
            h-oob=[oob.then_some("outer")];
    }
}

/// The word beside Post on how the draft stands.
pub fn state_line(text: &str, oob: bool) -> Markup {
    html! {
        span id="draft-state" class="draft-state" role="status" h-oob=[oob.then_some("outer")] { (text) }
    }
}

/// Saves the composer two seconds after typing stops. Hidden: it only
/// listens.
pub fn saver() -> Markup {
    html! {
        div hidden h-post="/draft" h-trigger="input from:#compose debounce:2s" h-include="#compose"
            h-target="#draft-state" h-swap="outer" h-busy="false" {}
    }
}

/// A post is on its way: its draft goes. During an undo window it's kept
/// by the hold token, for Undo to put back.
pub fn sent(app: &App, saved: Option<u64>, held: Option<(u64, nip37::Form)>) {
    if let Some(h) = saved {
        app.core.remove_draft(h);
    }
    if let Some((token, form)) = held {
        app.held_drafts.lock().unwrap().insert(token, form);
    }
}

/// Undo took a post back: it returns to Drafts. Whether there was one.
pub fn restore(app: &App, token: u64) -> bool {
    let Some(form) = app.held_drafts.lock().unwrap().remove(&token) else {
        return false;
    };
    if form.is_blank() {
        return false;
    }
    app.core.put_draft(None, &form).is_some()
}

/// A post went out after its window: nothing to put back.
pub fn forget(app: &App, token: u64) {
    app.held_drafts.lock().unwrap().remove(&token);
}

#[derive(Deserialize)]
pub struct SaveForm {
    #[serde(default)]
    content: String,
    #[serde(default)]
    key: String,
    #[serde(default)]
    saved: Option<String>,
    reply: Option<String>,
    quote: Option<String>,
    /// Save draft was pressed: sync it now.
    sync: Option<String>,
    #[serde(flatten)]
    tabbed: compose::TabFields,
}

/// POST /draft: keep what the composer holds.
pub async fn save(
    State(app): State<Shared>,
    headers: HeaderMap,
    Form(f): Form<SaveForm>,
) -> Response {
    let helm = shell::is_helm_request(&headers);
    let saved = f.saved.as_deref().and_then(|s| s.parse::<u64>().ok());
    let attached = app
        .attachments
        .lock()
        .unwrap()
        .get(&f.key)
        .cloned()
        .unwrap_or_default();
    let reply = compose::find(&app, f.reply.as_deref()).await;
    let quote = compose::find(&app, f.quote.as_deref()).await;
    let form = form_of(
        &app,
        f.content.trim_end(),
        reply.as_ref(),
        quote.as_ref(),
        &attached,
        &f.tabbed.fields(),
    );
    let (handle, word) = if form.is_blank() {
        // Emptied: the draft goes too.
        if let Some(h) = saved {
            app.core.remove_draft(h);
        }
        (None, "")
    } else {
        match app.core.put_draft(saved, &form) {
            Some(h) => (Some(h), "Draft saved"),
            None => (saved, "Couldn't save the draft"),
        }
    };
    let sync = f.sync.is_some() && handle.is_some();
    if sync {
        app.core.push_drafts();
    }
    if !helm {
        app.flash(match (handle, sync) {
            (Some(_), true) => Flash::Ok("Draft saved. It syncs to your relays, encrypted.".into()),
            (Some(_), false) => Flash::Ok("Draft saved.".into()),
            (None, _) => Flash::Error("Write something first.".into()),
        });
        let to = match handle {
            Some(h) => format!("/new?draft={h}"),
            None => "/new".into(),
        };
        return Redirect::to(&to).into_response();
    }
    let word = if sync {
        "Draft saved and syncing"
    } else {
        word
    };
    let mut res = shell::fragment(html! {
        (state_line(word, false))
        (handle_field(handle, true))
    });
    let h = res.headers_mut();
    h.insert("H-Retarget", HeaderValue::from_static("#draft-state"));
    h.insert("H-Reswap", HeaderValue::from_static("outer"));
    res
}

// --- the Drafts page --------------------------------------------------------

/// GET /drafts: every draft, newest first. Opening the page syncs and
/// decrypts; the list follows along until that's done.
pub async fn page(State(app): State<Shared>) -> Response {
    if !app.drafts_syncing.swap(true, Ordering::SeqCst) {
        let mut done = app.core.refresh_drafts();
        let flag = app.drafts_syncing.clone();
        tokio::spawn(async move {
            while done.recv().await.is_some() {}
            flag.store(false, Ordering::SeqCst);
        });
    }
    let body = html! {
        (list(&app))
    };
    shell::page(&app, "Drafts", Nav::None, body)
}

/// GET /drafts/list: the list again, while it's still syncing.
pub async fn list_piece(State(app): State<Shared>) -> Response {
    shell::fragment(list(&app))
}

fn list(app: &App) -> Markup {
    let rows = app.core.draft_rows();
    let unreached = app.core.drafts_unreached();
    let syncing = app.drafts_syncing.load(Ordering::SeqCst);
    html! {
        section id="drafts" class="drafts" aria-live="polite"
            h-get=[syncing.then_some("/drafts/list")] h-trigger=[syncing.then_some("every 2s")]
            h-target=[syncing.then_some("#drafts")] h-swap=[syncing.then_some("outer")] h-push-url=[syncing.then_some("false")] {
            @if app.core.drafts_unsaved() {
                p class="notice error" role="alert" { "Satori can't save drafts on this server right now." }
            }
            @if !unreached.is_empty() {
                p class="notice" {
                    "Couldn't sync drafts with " (unreached.join(", ")) ". They're safe on this server. Check your relays in Settings."
                }
            }
            @if syncing { p class="state quiet" { "Checking your relays…" } }
            @if rows.is_empty() {
                @if !syncing { p class="state" { "What you don't post is kept here, and syncs encrypted." } }
            } @else {
                ul class="draft-list" {
                    @for row in &rows { (draft_row(row)) }
                }
            }
        }
    }
}

/// What kind of post a draft is.
fn label(row: &DraftRow, form: Option<&Result<nip37::Form, String>>) -> &'static str {
    match (form, row.kind) {
        (Some(Ok(f)), _) if f.reply().is_some() => "Reply",
        (Some(Ok(f)), _) if f.quote().is_some() => "Quote",
        (_, Some(1)) => "Post",
        (_, Some(20)) => "Photo",
        (_, Some(21 | 22)) => "Video",
        (_, Some(1068)) => "Poll",
        (_, Some(1111)) => "Reply",
        (_, Some(30023)) => "Article",
        _ => "Draft",
    }
}

/// Whether this composer can carry on with it: a note, reply or quote.
/// The drafts this composer can open: every tab's, but not a NIP-22
/// comment's, which it can't write yet.
fn editable(form: &nip37::Form) -> bool {
    compose::Tab::of_shape(form.shape).is_some()
}

fn draft_row(row: &DraftRow) -> Markup {
    let form = row.inner.as_ref().map(|inner| inner.form());
    let label = label(row, form.as_ref());
    let text = match (&row.inner, &form) {
        (None, _) => None,
        (Some(_), Some(Ok(f))) => Some(f.text.as_str()),
        (Some(inner), _) => Some(inner.content.as_str()),
    };
    let snippet = match (&row.inner, text) {
        (None, _) => "Encrypted. Waiting for your signer.".to_string(),
        (Some(inner), Some(t)) => {
            let first = t.lines().find(|l| !l.trim().is_empty());
            inner.title().or(first).unwrap_or("No text yet").to_string()
        }
        _ => String::new(),
    };
    // Why it opens read-only here, if it does.
    let read_only: Option<String> = match &form {
        Some(Err(why)) => Some(why.clone()),
        Some(Ok(f)) if !editable(f) => Some(format!(
            "Satori on the web can't write {} yet",
            match f.shape {
                Shape::Comment => "comments",
                Shape::Photo => "photo posts",
                Shape::Video => "video posts",
                Shape::Poll => "polls",
                Shape::Article => "articles",
                Shape::Note => "notes",
            }
        )),
        _ => None,
    };
    let open = matches!(&form, Some(Ok(f)) if editable(f));
    html! {
        li class="draft" {
            div class="draft-main" {
                p class="draft-meta" {
                    span class="draft-kind" { (label) }
                    " · " (render::age(Timestamp::from(row.at)))
                    @if read_only.is_some() { " · Read-only" } @else if !row.synced { " · Not synced" }
                }
                @if open {
                    a class="draft-snippet" href={ "/new?draft=" (row.handle) } { (snippet) }
                } @else {
                    p class="draft-snippet" { (snippet) }
                }
                @if let (Some(why), Some(t)) = (&read_only, text) {
                    details class="draft-full" {
                        summary { "Show it all" }
                        p class="card-meta" { (why) ". Copy the words, or finish it in Satori for desktop or Android." }
                        pre class="draft-text" { (t) }
                    }
                }
            }
            @let dialog = crate::render::dialog_id("draft");
            button class="quiet" type="button" popovertarget=(dialog) aria-label={ "Delete draft: " (snippet) } { "Delete" }
            (crate::render::confirm(&dialog, "Delete this draft?", "It goes from your relays too.", html! {
                form method="post" action={ "/drafts/" (row.handle) "/delete" } h-target="#drafts" h-swap="outer" {
                    button class="primary" type="submit" { "Delete draft" }
                }
            }))
        }
    }
}

/// POST /drafts/{handle}/delete: here, then on the relays.
pub async fn delete(
    State(app): State<Shared>,
    Path(handle): Path<u64>,
    headers: HeaderMap,
) -> Response {
    app.core.remove_draft(handle);
    if shell::is_helm_request(&headers) {
        return shell::fragment(list(&app));
    }
    app.flash(Flash::Ok("Draft deleted.".into()));
    Redirect::to("/drafts").into_response()
}

/// What the composer opens with, for `/new?draft=`: the words, files
/// and context of a draft it can carry on with.
pub struct Opened {
    pub handle: u64,
    pub text: String,
    pub fields: compose::Fields,
    pub attached: Vec<Attachment>,
    pub reply: Option<Event>,
    pub quote: Option<Event>,
}

/// Open a draft in the composer, finding what it replies to and quotes.
/// `Err` says why it can't open (it then stays in Drafts).
pub async fn open(app: &App, handle: u64) -> Result<Opened, &'static str> {
    let row = app
        .core
        .draft_rows()
        .into_iter()
        .find(|r| r.handle == handle)
        .ok_or("That draft isn't here any more.")?;
    let inner = row
        .inner
        .ok_or("That draft is still encrypted. Open Drafts so your signer can decrypt it.")?;
    let form = inner
        .form()
        .ok()
        .filter(editable)
        .ok_or("Satori's web composer can't open that draft.")?;
    let missing =
        "Can't find the post this replies to or quotes, so it can't open yet. Your draft is safe.";
    let reply = match form.reply() {
        Some(r) => {
            let mut rx = app.core.event_by_ref(r);
            Some(
                tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
                    .await
                    .ok()
                    .flatten()
                    .flatten()
                    .ok_or(missing)?,
            )
        }
        None => None,
    };
    let quote = match form.quote() {
        Some(id) => Some(
            compose::find(app, Some(&id.to_hex()))
                .await
                .ok_or(missing)?,
        ),
        None => None,
    };
    let fields = compose::Fields {
        tab: compose::Tab::of_shape(form.shape).unwrap_or_default(),
        title: form.title.clone(),
        summary: form.summary.clone(),
        image: form.image.clone(),
        topics: form.topics.join(", "),
        options: form.options.clone(),
        multi: form.multi,
        identifier: form.identifier.clone(),
    };
    Ok(Opened {
        handle,
        fields,
        text: form.text,
        attached: form
            .imetas
            .iter()
            .filter_map(|t| Attachment::from_imeta(t))
            .collect(),
        reply,
        quote,
    })
}
