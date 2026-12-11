//! The spike (satori-web#2): Satori for the web on `satori-core`.
//!
//! A week-long test of whether the core can serve a web app as it is:
//! bunker sign-in, the home feed read until a deadline, a thread page, and
//! NIP-07 signing through hext.js with the core's `Browser` signer. It
//! answers that question; it isn't 0.8.0. No sessions or access control
//! yet (it binds to 127.0.0.1 only), no CSP beyond the basics, and the
//! pages are plain.
//!
//! Signing through the browser follows the wire contract the TypeScript
//! app already uses: a response with `H-Nostr-Sign: <url>` and the request
//! as JSON makes hext.js ask the extension and post the answer to `<url>`.
//! Here the core asks: an action's handler waits for either its result or
//! a signer request, and a signer request becomes that response. The
//! answer resumes the core, and its handler waits again. Requests no page
//! started (relay auth, list decryption) reach the browser through a poll.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Form, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use maud::{DOCTYPE, Markup, html};
use nostr::prelude::*;
use satori_core::browser_signer::{BrowserOp, BrowserRequest, BrowserSigner};
use satori_core::manager::{
    ConnectEvent, ConnectRx, Core, FeedEvent, Profile, PublishEvent, PublishRx,
};
use serde::Deserialize;
use tokio::sync::{Mutex, mpsc};

/// How long a page waits for relays before it renders what it has.
const FEED_DEADLINE: Duration = Duration::from_millis(2500);
/// How long an action waits for its result before saying it's still going.
const ACTION_DEADLINE: Duration = Duration::from_secs(45);
const CHALLENGE_TTL: Duration = Duration::from_secs(300);

struct App {
    core: Arc<Core>,
    /// Requests the Browser signer is waiting on, for the page to carry.
    requests: Mutex<Option<mpsc::UnboundedReceiver<BrowserRequest>>>,
    browser: std::sync::Mutex<Option<Browser>>,
    /// The action a signer request interrupted; the answer resumes it.
    flow: Mutex<Option<Flow>>,
    challenges: std::sync::Mutex<HashMap<String, Instant>>,
    bootstrapped: std::sync::atomic::AtomicBool,
}

struct Browser {
    signer: Arc<BrowserSigner>,
    /// What each open request asked, so its answer is read the right way.
    ops: HashMap<u64, &'static str>,
}

enum Flow {
    Connect(ConnectRx),
    Publish(PublishRx),
}

type Shared = Arc<App>;

fn main() {
    // No Secret Service in a container: secrets live in their 0600 files
    // (satori-desktop#133). The data folder comes from XDG_DATA_HOME.
    satori_core::secrets::use_files_only();
    // The core runs its own runtime, and resuming a saved session blocks
    // on it, so both happen before the web server's runtime starts.
    let core = Arc::new(Core::new());
    let (session, notice) = core.init();
    eprintln!(
        "[web] resumed: {}{}",
        session.is_some(),
        notice.map(|n| format!(" ({n})")).unwrap_or_default()
    );
    let app = Arc::new(App {
        core,
        requests: Mutex::new(None),
        browser: std::sync::Mutex::new(None),
        flow: Mutex::new(None),
        challenges: std::sync::Mutex::new(HashMap::new()),
        bootstrapped: std::sync::atomic::AtomicBool::new(false),
    });
    let public = std::env::var("SATORI_PUBLIC").unwrap_or_else(|_| "../public".into());
    let router = Router::new()
        .route("/", get(home))
        .route("/login", get(login_page).post(login_bunker))
        .route("/login/nip07", post(login_nip07))
        .route("/login/nip07/verify", post(login_nip07_verify))
        .route("/thread/{id}", get(thread))
        .route("/post", post(post_note))
        .route("/undo/{token}", post(undo))
        .route("/signer/next", get(signer_next))
        .route("/signer/{id}", post(signer_answer))
        .fallback_service(tower_http::services::ServeDir::new(public))
        .with_state(app);
    let addr = std::env::var("SATORI_ADDR").unwrap_or_else(|_| "127.0.0.1:8137".into());
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(async move {
            let listener = tokio::net::TcpListener::bind(&addr).await.expect("bind");
            eprintln!("[web] listening on http://{addr}");
            axum::serve(listener, router).await.expect("serve");
        });
}

// --- pages -------------------------------------------------------------------

fn page(title: &str, signed_in_browser: bool, body: Markup) -> Response {
    let markup = html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="referrer" content="no-referrer";
                title { (title) " · Satori" }
                link rel="stylesheet" href="/styles.css";
                script src="/helm.js" defer {}
                script type="module" src="/hext.js" {}
            }
            body h-boost {
                div #app {
                    div h-error class="error-region" role="alert" aria-live="polite" {}
                    (body)
                }
                @if signed_in_browser {
                    // Carries signer requests no page started (relay auth,
                    // list decryption) to the extension.
                    div h-get="/signer/next" h-trigger="every 3s" h-swap="none" h-push-url="false" {}
                }
                div class="toast signing-toast" role="status" aria-live="polite" {
                    span class="sign-await" { "Waiting for your signer…" }
                    span class="sign-work" { "Finishing up…" }
                }
            }
        }
    };
    with_security_headers(markup.into_response())
}

fn with_security_headers(mut res: Response) -> Response {
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; img-src 'self' data: https:; style-src 'self'; script-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'",
        ),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    res
}

fn fragment(m: Markup) -> Response {
    with_security_headers(m.into_response())
}

fn browser_signed_in(app: &App) -> bool {
    app.browser.lock().unwrap().is_some()
}

async fn login_page(State(app): State<Shared>) -> Response {
    if app.core.pubkey().is_some() {
        return Redirect::to("/").into_response();
    }
    page("Sign in", false, login_form(None))
}

fn login_form(error: Option<&str>) -> Markup {
    html! {
        div class="signin" {
            h1 { "Satori" }
            p class="sub" { "Sign in with a Nostr signer. Your key never touches Satori." }
            div data-nip07-only {
                form class="ext-form" action="/login/nip07" method="post" h-post {
                    button class="ext-signin" type="submit" { "Sign in with extension" }
                }
                div class="signin-or" { "or paste a bunker URI" }
            }
            form action="/login" method="post" h-post {
                input name="uri" type="text" placeholder="bunker://…" autocomplete="off" spellcheck="false" required;
                button class="connect-btn" type="submit" { "Connect" }
            }
            @if let Some(e) = error {
                p class="status" { span class="err" { (e) } }
            }
        }
    }
}

async fn home(State(app): State<Shared>) -> Response {
    if app.core.pubkey().is_none() {
        return Redirect::to("/login").into_response();
    }
    render_home(&app).await
}

/// After signing in: the home page, swapped in for the whole body. hext.js
/// posts the signed challenge with fetch, which follows a redirect without
/// telling the page, so the page would stay on the sign-in form (the
/// TypeScript app's LAND_ON_FEED, src/routes/common.ts).
async fn land_on_home(app: &App) -> Response {
    let mut res = render_home(app).await;
    let h = res.headers_mut();
    h.insert("H-Push-Url", HeaderValue::from_static("/"));
    h.insert("H-Retarget", HeaderValue::from_static("body"));
    h.insert("H-Reselect", HeaderValue::from_static("body"));
    h.insert("H-Reswap", HeaderValue::from_static("inner"));
    res
}

async fn render_home(app: &App) -> Response {
    let kinds = satori_core::store::visible_kinds();
    // The first load arms the core's background work, as desktop's first
    // feed does; later loads refresh.
    let rx = if app
        .bootstrapped
        .swap(true, std::sync::atomic::Ordering::SeqCst)
    {
        app.core.refresh(kinds, None)
    } else {
        app.core.bootstrap(kinds)
    };
    let (notes, profiles, failed) = collect(rx, FEED_DEADLINE).await;
    let body = html! {
        form class="compose" action="/post" method="post" h-post h-target="#compose-status" h-swap="inner" h-push-url="false" {
            textarea name="content" rows="3" placeholder="What's on your mind?" required {}
            button type="submit" { "Post" }
        }
        div #compose-status {}
        @if let Some(e) = failed { p class="notice error" { (e) } }
        @if notes.is_empty() { p class="empty" { "Nothing here yet. Relays may still be answering; reload in a moment." } }
        @for ev in &notes { (note_card(ev, &profiles)) }
    };
    page("Home", browser_signed_in(&app), body)
}

async fn thread(State(app): State<Shared>, Path(id): Path<String>) -> Response {
    let Ok(id) = EventId::parse(&id) else {
        return (StatusCode::NOT_FOUND, "Not a post id").into_response();
    };
    // thread() brings the replies; the post itself comes from the store or
    // the indexers, as desktop's thread view gets it before opening.
    let mut root = app.core.note_by_id(id);
    let ((mut notes, mut profiles, failed), root) =
        tokio::join!(collect(app.core.thread(id), FEED_DEADLINE), async {
            tokio::time::timeout(FEED_DEADLINE, root.recv())
                .await
                .ok()
                .flatten()
                .flatten()
        },);
    if let Some(root) = root
        && !notes.iter().any(|n| n.id == root.id)
    {
        notes.push(root);
    }
    // Names for whoever the replies page didn't cover.
    let missing: Vec<PublicKey> = notes
        .iter()
        .map(|n| n.pubkey)
        .filter(|pk| !profiles.contains_key(pk))
        .collect();
    if !missing.is_empty() {
        let (_, more, _) = collect(
            app.core.ensure_profiles(missing),
            Duration::from_millis(1200),
        )
        .await;
        profiles.extend(more);
    }
    notes.sort_by_key(|e| e.created_at);
    let body = html! {
        p { a href="/" { "← Home" } }
        @if let Some(e) = failed { p class="notice error" { (e) } }
        @if notes.is_empty() { p class="empty" { "Couldn't find this post yet." } }
        @for ev in &notes { (note_card(ev, &profiles)) }
    };
    page("Thread", browser_signed_in(&app), body)
}

/// Read a feed channel until the deadline, keeping the newest page of
/// each kind of answer: the store's first, then the relays'.
async fn collect(
    mut rx: satori_core::manager::FeedRx,
    deadline: Duration,
) -> (Vec<Event>, HashMap<PublicKey, Profile>, Option<String>) {
    let mut notes: HashMap<EventId, Event> = HashMap::new();
    let mut profiles = HashMap::new();
    let mut failed = None;
    let stop = tokio::time::sleep(deadline);
    tokio::pin!(stop);
    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
                Some(FeedEvent::Loaded(p)) | Some(FeedEvent::Restart(p)) => {
                    for e in p.notes { notes.insert(e.id, e); }
                    for pr in p.profiles { profiles.insert(pr.pubkey, pr); }
                }
                Some(FeedEvent::Replies(es, ps)) => {
                    for e in es { notes.insert(e.id, e); }
                    for pr in ps { profiles.insert(pr.pubkey, pr); }
                }
                Some(FeedEvent::Profiles(ps)) => {
                    for pr in ps { profiles.insert(pr.pubkey, pr); }
                }
                Some(FeedEvent::Failed(e)) => failed = Some(e),
                Some(_) => {}
                None => break,
            },
            _ = &mut stop => break,
        }
    }
    let mut notes: Vec<Event> = notes.into_values().collect();
    notes.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    (notes, profiles, failed)
}

fn note_card(ev: &Event, profiles: &HashMap<PublicKey, Profile>) -> Markup {
    let (shown, reposter) = match ev.kind {
        Kind::Repost => match Event::from_json(&ev.content) {
            Ok(inner) if inner.verify().is_ok() => (inner, Some(ev.pubkey)),
            _ => (ev.clone(), None),
        },
        _ => (ev.clone(), None),
    };
    let name = |pk: &PublicKey| {
        profiles
            .get(pk)
            .map(|p| p.display())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| short_npub(pk))
    };
    html! {
        article class="note" {
            @if let Some(r) = reposter { p class="repost-label" { (name(&r)) " reposted" } }
            header {
                strong { (name(&shown.pubkey)) }
                " · "
                a href={ "/thread/" (shown.id.to_hex()) } { (age(shown.created_at)) }
            }
            p class="content" { (shown.content) }
        }
    }
}

/// A short age, like the TypeScript app's ("5m", "2h", "3d").
fn age(at: Timestamp) -> String {
    let secs = Timestamp::now().as_secs().saturating_sub(at.as_secs());
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86400),
    }
}

fn short_npub(pk: &PublicKey) -> String {
    let n = pk.to_bech32().unwrap_or_default();
    format!(
        "{}…{}",
        &n[..10.min(n.len())],
        &n[n.len().saturating_sub(4)..]
    )
}

// --- bunker sign-in ----------------------------------------------------------

#[derive(Deserialize)]
struct BunkerForm {
    uri: String,
}

async fn login_bunker(State(app): State<Shared>, Form(f): Form<BunkerForm>) -> Response {
    let uri = f.uri.trim().to_owned();
    if uri.is_empty() {
        return page(
            "Sign in",
            false,
            login_form(Some("Paste a bunker:// connection string.")),
        );
    }
    drive(&app, Flow::Connect(app.core.connect_bunker(uri))).await
}

// --- NIP-07 sign-in ----------------------------------------------------------

/// Ask the extension to sign a single-use challenge, as the TypeScript app
/// does: the signature proves the key, then the Browser signer takes over.
async fn login_nip07(State(app): State<Shared>) -> Response {
    let nonce = format!("{:032x}", rand::random::<u128>());
    {
        let mut c = app.challenges.lock().unwrap();
        c.retain(|_, at| at.elapsed() < CHALLENGE_TTL);
        c.insert(nonce.clone(), Instant::now());
    }
    let template = serde_json::json!({
        "kind": 27235,
        "created_at": Timestamp::now().as_secs(),
        "tags": [["u", "/login/nip07/verify"], ["method", "POST"], ["challenge", nonce]],
        "content": "",
    });
    sign_request("/login/nip07/verify", "sign_event", &template)
}

async fn login_nip07_verify(State(app): State<Shared>, body: Bytes) -> Response {
    let refuse = |msg: &str| page("Sign in", false, login_form(Some(msg)));
    let Ok(ev) = Event::from_json(&body) else {
        return refuse("The extension didn't return a signed event.");
    };
    let nonce = ev
        .tags
        .iter()
        .find(|t| t.kind() == "challenge")
        .and_then(|t| t.content())
        .map(str::to_owned);
    let live = nonce.is_some_and(|n| {
        app.challenges
            .lock()
            .unwrap()
            .remove(&n)
            .is_some_and(|at| at.elapsed() < CHALLENGE_TTL)
    });
    let fresh =
        Timestamp::now().as_secs().abs_diff(ev.created_at.as_secs()) <= CHALLENGE_TTL.as_secs();
    if ev.kind != Kind::Custom(27235) || ev.verify().is_err() || !live || !fresh {
        return refuse("Couldn't verify the extension's signature. Try again.");
    }
    let (signer, requests) = BrowserSigner::new(ev.pubkey);
    let signer = Arc::new(signer);
    *app.requests.lock().await = Some(requests);
    *app.browser.lock().unwrap() = Some(Browser {
        signer: Arc::clone(&signer),
        ops: HashMap::new(),
    });
    drive(&app, Flow::Connect(app.core.sign_in_browser(signer))).await
}

// --- posting -----------------------------------------------------------------

#[derive(Deserialize)]
struct PostForm {
    content: String,
}

async fn post_note(State(app): State<Shared>, Form(f): Form<PostForm>) -> Response {
    if f.content.trim().is_empty() {
        return fragment(html! { p class="notice error" { "Write something first." } });
    }
    let rx = app.core.post_note(f.content, None, vec![], None, vec![]);
    drive(&app, Flow::Publish(rx)).await
}

/// Cancel a post still in its undo window: nothing has been sent yet.
async fn undo(State(app): State<Shared>, Path(token): Path<u64>) -> Response {
    app.core.undo(token);
    fragment(html! { p class="notice" { "Undone. Nothing was posted." } })
}

// --- the signer round trip ---------------------------------------------------

/// Wait for the action's result or for a request the browser must answer,
/// whichever comes first. A request becomes an `H-Nostr-Sign` response, and
/// the action waits in `app.flow` for the answer to resume it.
async fn drive(app: &App, mut flow: Flow) -> Response {
    let stop = tokio::time::sleep(ACTION_DEADLINE);
    tokio::pin!(stop);
    let mut requests = app.requests.lock().await;
    loop {
        let next_request = async {
            match requests.as_mut() {
                Some(rx) => rx.recv().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            Some(req) = next_request => {
                drop(requests);
                *app.flow.lock().await = Some(flow);
                return carry(app, req);
            }
            step = step(&mut flow) => match step {
                Some(Step::Landed) => return land_on_home(app).await,
                Some(Step::Done(res)) => return res,
                None => {}
            },
            _ = &mut stop => {
                return fragment(html! { p class="notice" { "Still working. Reload in a moment to see the result." } });
            }
        }
    }
}

enum Step {
    Done(Response),
    /// Signed in: show the home page.
    Landed,
}

/// One event from the action; `Some` when it's finished.
async fn step(flow: &mut Flow) -> Option<Step> {
    step_inner(flow).await
}

async fn step_inner(flow: &mut Flow) -> Option<Step> {
    use Step::Done;
    match flow {
        Flow::Connect(rx) => match rx.recv().await {
            Some(ConnectEvent::Approved(_)) => Some(Step::Landed),
            Some(ConnectEvent::AuthUrl(url)) => Some(Done(page(
                "Approve",
                false,
                html! {
                    div class="signin" {
                        p { "Your signer needs you to approve this connection." }
                        a class="ext-signin" href=(url) target="_blank" rel="noopener noreferrer" { "Open your signer to approve" }
                    }
                },
            ))),
            Some(ConnectEvent::Failed(e)) => {
                Some(Done(page("Sign in", false, login_form(Some(&e)))))
            }
            Some(ConnectEvent::RelayScreened(_)) => Some(Done(page(
                "Sign in",
                false,
                login_form(Some(
                    "That bunker uses a private-network relay, which Satori doesn't dial.",
                )),
            ))),
            Some(_) => None,
            None => Some(Done(page(
                "Sign in",
                false,
                login_form(Some("The sign-in stopped. Try again.")),
            ))),
        },
        Flow::Publish(rx) => match rx.recv().await {
            Some(PublishEvent::Held {
                token, hold_secs, ..
            }) => Some(Done(fragment(html! {
                p class="notice" {
                    "Posting in " (hold_secs) " seconds. "
                    form action={ "/undo/" (token) } method="post" h-post h-target="#compose-status" h-swap="inner" h-push-url="false" {
                        button type="submit" { "Undo" }
                    }
                }
            }))),
            Some(PublishEvent::Committed { .. }) => {
                Some(Done(fragment(html! { p class="notice" { "Posted." } })))
            }
            Some(PublishEvent::Failed { error, .. }) => {
                Some(Done(fragment(html! { p class="notice error" { (error) } })))
            }
            Some(_) => None,
            None => Some(Done(fragment(
                html! { p class="notice error" { "Posting stopped unexpectedly." } },
            ))),
        },
    }
}

/// Turn a core request into the response hext.js answers.
fn carry(app: &App, req: BrowserRequest) -> Response {
    let (method, body) = match &req.op {
        BrowserOp::SignEvent(u) => (
            "sign_event",
            serde_json::json!({
                "kind": u.kind.as_u16(),
                "created_at": u.created_at.as_secs(),
                "tags": u.tags.iter().map(|t| t.as_slice().to_vec()).collect::<Vec<_>>(),
                "content": u.content,
                "pubkey": u.pubkey.to_hex(),
            }),
        ),
        BrowserOp::Nip44Encrypt { peer, plaintext } => (
            "nip44_encrypt",
            serde_json::json!({ "pubkey": peer.to_hex(), "plaintext": plaintext }),
        ),
        BrowserOp::Nip44Decrypt { peer, payload } => (
            "nip44_decrypt",
            serde_json::json!({ "pubkey": peer.to_hex(), "ciphertext": payload }),
        ),
    };
    if let Some(b) = app.browser.lock().unwrap().as_mut() {
        b.ops.insert(req.id, method);
    }
    sign_request(&format!("/signer/{}", req.id), method, &body)
}

/// The wire contract's "please sign this" (src/http.ts sendSignRequest):
/// the JSON is escaped so no `<`, `>` or `&` reaches a client that parses
/// it as HTML.
fn sign_request(continuation: &str, method: &str, body: &serde_json::Value) -> Response {
    let json = body
        .to_string()
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e");
    let mut res = with_security_headers((StatusCode::OK, json).into_response());
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    h.insert(
        "H-Nostr-Sign",
        HeaderValue::from_str(continuation).expect("ascii url"),
    );
    h.insert(
        "H-Nostr-Method",
        HeaderValue::from_str(method).expect("ascii method"),
    );
    h.insert("H-Reswap", HeaderValue::from_static("none"));
    res
}

/// The browser's answer to request `id`. Resumes whatever action asked.
async fn signer_answer(State(app): State<Shared>, Path(id): Path<u64>, body: Bytes) -> Response {
    let (signer, method) = {
        let mut guard = app.browser.lock().unwrap();
        let Some(b) = guard.as_mut() else {
            return StatusCode::CONFLICT.into_response();
        };
        (Arc::clone(&b.signer), b.ops.remove(&id))
    };
    let text = String::from_utf8_lossy(&body).into_owned();
    let answer = match method {
        Some("sign_event") => Ok(text),
        Some(_) => match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(v) => match (
                v.get("result").and_then(|r| r.as_str()),
                v.get("error").and_then(|e| e.as_str()),
            ) {
                (Some(r), _) => Ok(r.to_owned()),
                (None, Some(e)) => Err(e.to_owned()),
                _ => Err("the browser sent no result".to_owned()),
            },
            Err(_) => Err("the browser's answer wasn't JSON".to_owned()),
        },
        None => return StatusCode::NOT_FOUND.into_response(),
    };
    signer.resolve(id, answer);
    match app.flow.lock().await.take() {
        Some(flow) => drive(&app, flow).await,
        // A request no page started: nothing to show.
        None => no_swap(),
    }
}

/// The poll's turn: a waiting request no action is carrying, if any.
async fn signer_next(State(app): State<Shared>) -> Response {
    // An action that's waiting carries its own requests.
    let Ok(mut requests) = app.requests.try_lock() else {
        return no_swap();
    };
    match requests.as_mut().map(|rx| rx.try_recv()) {
        Some(Ok(req)) => {
            drop(requests);
            carry(&app, req)
        }
        _ => no_swap(),
    }
}

fn no_swap() -> Response {
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut()
        .insert("H-Reswap", HeaderValue::from_static("none"));
    res
}
