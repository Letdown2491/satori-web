//! Waiting on the core, and carrying its signer requests to the browser.
//!
//! An action (signing in, following, posting) starts a core flow and waits for either
//! its result or a request the browser must answer, whichever comes first.
//! A request becomes the wire contract's "please sign this" response
//! (`H-Nostr-Sign`, as 0.7's `src/http.ts` sends it); hext.js asks the
//! extension and posts the answer to `/signer/<id>`, which resumes the core
//! and waits again. Requests no page started (relay logins, private lists)
//! reach the browser through a poll on every page.
//!
//! A sign-in can also wait on the user, approving in their bunker app. When
//! that takes longer than a request should, the flow is kept and the page
//! checks back (`/login/wait`), without JavaScript too.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use satori_core::browser_signer::{BrowserOp, BrowserRequest, BrowserSigner};
use satori_core::manager::{
    ConnectRx, DmEvent, PublishEvent, PublishRx, ScheduleEvent, WalletResultRx,
};
use satori_core::wallet::WalletEvent;
use tokio::sync::{Mutex, Notify, mpsc};

use crate::pages::login;
use crate::shell;
use crate::state::{App, Shared};

/// How long an action waits before the page says it's still working.
const ACTION_DEADLINE: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct Hub {
    /// Requests the Browser signer is waiting on, for the page to carry.
    requests: Mutex<Option<mpsc::UnboundedReceiver<BrowserRequest>>>,
    browser: std::sync::Mutex<Option<Browser>>,
    /// The actions signer requests interrupted, by request. Its answer
    /// resumes one.
    interrupted: std::sync::Mutex<HashMap<u64, Parked>>,
    /// Tells waiting actions that the account signed out.
    gone: Notify,
    /// Tells them that another signer takes over, as after a sign-in on
    /// another device. They carry on, but their pages stop waiting.
    replaced: Notify,
    /// A sign-in still waiting for the user's signer app.
    pub waiting_login: Mutex<Option<login::Waiting>>,
}

/// An action waiting for the browser to answer a request.
struct Parked {
    since: Instant,
    flow: Flow,
}

/// After this, [`Flow::Work`] isn't picked up again: the answer came long
/// after anyone was waiting for it.
const PARKED_LASTS: Duration = Duration::from_secs(120);

/// Nobody answers after this, so the action is forgotten.
const FORGET_PARKED: Duration = Duration::from_secs(600);

struct Browser {
    signer: Arc<BrowserSigner>,
    /// What each open request asked, so its answer is read the right way.
    ops: HashMap<u64, &'static str>,
}

pub enum Flow {
    /// A sign-in; `true` when the browser signs (an extension).
    Connect(ConnectRx, bool),
    /// Publishing: following, muting, posting. The action says how its
    /// result looks.
    Publish(PublishRx, Render),
    /// A post signed now and kept until its time.
    Schedule(mpsc::UnboundedReceiver<ScheduleEvent>, Render),
    /// A zap: its request is signed, then the wallet pays.
    Zap(ZapWait, Render),
    /// Opening new direct messages: the browser decrypts them in batches.
    Dms(mpsc::UnboundedReceiver<DmEvent>, Render),
    /// Anything else that may need a signature, up to its own page. The
    /// other is what to show when it takes too long.
    Work(Work, Late),
}

type Work = std::pin::Pin<Box<dyn Future<Output = Response> + Send>>;
type Late = Box<dyn FnOnce(&App) -> Response + Send + Sync>;

/// A zap's payments, one for each person it pays.
pub struct ZapWait {
    rx: WalletResultRx,
    /// Payments that haven't ended.
    left: usize,
    total: usize,
    paid: usize,
    failed: Option<String>,
    /// Payments the wallet said nothing certain about.
    unsure: usize,
}

impl ZapWait {
    fn new(rx: WalletResultRx, total: usize) -> Self {
        Self {
            rx,
            left: total,
            total,
            paid: 0,
            failed: None,
            unsure: 0,
        }
    }

    /// Take the next event in; the zap's outcome once all have ended.
    fn take(&mut self, ev: Option<WalletEvent>) -> Option<Outcome> {
        match ev {
            Some(WalletEvent::ZapPaid { .. }) => self.paid += 1,
            Some(WalletEvent::ZapUncertain { .. }) => self.unsure += 1,
            Some(WalletEvent::ZapFailed { reason, .. }) => {
                self.failed.get_or_insert(reason);
            }
            // Refused before anything was paid.
            Some(WalletEvent::ZapBusy { .. }) => {
                return Some(Outcome::Failed("a zap here is already on its way".into()));
            }
            Some(_) => return None,
            None => {
                if self.paid == 0 && self.failed.is_none() && self.unsure == 0 {
                    self.unsure = 1;
                }
                self.left = 1;
            }
        }
        self.left -= 1;
        (self.left == 0).then(|| self.outcome())
    }

    fn outcome(&mut self) -> Outcome {
        let why = self.failed.take();
        if self.paid == self.total {
            return Outcome::Done;
        }
        if self.paid == 0 && self.unsure == 0 {
            return Outcome::Failed(why.unwrap_or_default());
        }
        if self.total == 1 {
            return Outcome::Unsure(
                "Your wallet didn't say whether it paid. Check it before you try again.".into(),
            );
        }
        let was = |n: usize| if n == 1 { "was" } else { "were" };
        let mut said = format!(
            "{} of the {} people in this split {} paid.",
            self.paid,
            self.total,
            was(self.paid)
        );
        if self.unsure > 0 {
            said.push_str(&format!(" Your wallet didn't say about {}.", self.unsure));
        }
        if let Some(why) = why {
            said.push_str(&format!(" {}", crate::render::sentence(&why)));
        }
        said.push_str(" Check your wallet before you try again.");
        Outcome::Unsure(said)
    }

    /// The page stops waiting. The core gives up on a split at its first
    /// receiver with no Lightning address, without ending the others, so
    /// say what is known rather than that it may still go through.
    fn out_of_time(&mut self) -> Outcome {
        if self.failed.is_some() && self.paid + self.unsure > 0 {
            return self.outcome();
        }
        Outcome::Slow
    }
}

/// How a publishing action ends, for its page to show.
pub enum Outcome {
    /// Signed and held for the undo window; nothing is sent until it ends.
    /// The channel says how it ends.
    Held {
        token: u64,
        hold_secs: u64,
        rx: PublishRx,
    },
    /// Signed and kept until `at` (Unix seconds).
    Scheduled {
        at: u64,
    },
    /// Sent, or there was nothing to change.
    Done,
    Failed(String),
    /// A zap that may have been paid, in full or in part: what to say.
    Unsure(String),
    Undone,
    /// Still working when the page stopped waiting; it finishes anyway.
    Slow,
    /// A file reached your media server: its address and NIP-92 tag.
    Uploaded {
        url: String,
        imeta: Vec<String>,
    },
}

pub type Render = Box<dyn FnOnce(&App, Outcome) -> Response + Send + Sync>;

/// Start a publishing action and wait for it, carrying signer requests.
pub async fn publish(app: &App, rx: PublishRx, render: Render) -> Response {
    drive(app, Flow::Publish(rx, render)).await
}

/// Start a zap and wait for the wallet's answers, one for each of the
/// `people` it pays, carrying signer requests.
pub async fn zap(app: &App, rx: WalletResultRx, people: usize, render: Render) -> Response {
    drive(app, Flow::Zap(ZapWait::new(rx, people), render)).await
}

/// Do something that may need a signature, carrying signer requests, and
/// show the page it ends with. When it takes too long it's dropped, and
/// `late` is shown.
pub async fn work(
    app: &App,
    work: impl Future<Output = Response> + Send + 'static,
    late: Late,
) -> Response {
    drive(app, Flow::Work(Box::pin(work), late)).await
}

/// Open new direct messages and wait for it, carrying the decrypt requests.
pub async fn dms(app: &App, rx: mpsc::UnboundedReceiver<DmEvent>, render: Render) -> Response {
    drive(app, Flow::Dms(rx, render)).await
}

/// Start scheduling a post and wait for it, carrying signer requests.
pub async fn schedule(
    app: &App,
    rx: mpsc::UnboundedReceiver<ScheduleEvent>,
    render: Render,
) -> Response {
    drive(app, Flow::Schedule(rx, render)).await
}

impl Hub {
    /// Link a new Browser signer: its requests now go to this browser.
    pub async fn link(
        &self,
        signer: Arc<BrowserSigner>,
        requests: mpsc::UnboundedReceiver<BrowserRequest>,
    ) {
        self.replaced.notify_waiters();
        *self.requests.lock().await = Some(requests);
        *self.browser.lock().unwrap() = Some(Browser {
            signer,
            ops: HashMap::new(),
        });
        self.interrupted.lock().unwrap().clear();
    }

    /// The account signed out.
    pub async fn unlink(&self) {
        // They hold the requests for as long as they wait.
        self.gone.notify_waiters();
        self.forget_browser().await;
    }

    /// A bunker signs now, so the browser no longer does.
    pub async fn replace_browser(&self) {
        if self.in_browser() {
            self.replaced.notify_waiters();
            self.forget_browser().await;
        }
    }

    async fn forget_browser(&self) {
        *self.requests.lock().await = None;
        *self.browser.lock().unwrap() = None;
        self.interrupted.lock().unwrap().clear();
        *self.waiting_login.lock().await = None;
    }

    fn park(&self, id: u64, flow: Flow) {
        let mut parked = self.interrupted.lock().unwrap();
        parked.retain(|_, p| p.since.elapsed() < FORGET_PARKED);
        let since = Instant::now();
        parked.insert(id, Parked { since, flow });
    }

    /// The action that request `id` interrupted, and no other.
    fn unpark(&self, id: u64) -> Option<Parked> {
        self.interrupted.lock().unwrap().remove(&id)
    }

    /// Whether this account signs in the browser, so pages carry the poll.
    pub fn in_browser(&self) -> bool {
        self.browser.lock().unwrap().is_some()
    }
}

/// How a finished step ends the request.
pub enum Step {
    Done(Response),
    /// A publishing action finished; its page renders the outcome.
    Ended(Outcome),
    /// A post is in its undo window; its channel goes to the page.
    Held {
        token: u64,
        hold_secs: u64,
    },
    /// A sign-in finished for this account.
    SignedIn(nostr::prelude::PublicKey),
    /// A sign-in now waits on the user (a code to scan, a page to open).
    Wait {
        uri: Option<String>,
        auth_url: Option<String>,
    },
}

/// Wait for the flow's result or a signer request, whichever comes first.
pub async fn drive(app: &App, mut flow: Flow) -> Response {
    let stop = tokio::time::sleep(ACTION_DEADLINE);
    tokio::pin!(stop);
    let gone = app.signer.gone.notified();
    tokio::pin!(gone);
    let replaced = app.signer.replaced.notified();
    tokio::pin!(replaced);
    // From now on, even while it waits for the lock.
    gone.as_mut().enable();
    replaced.as_mut().enable();
    // Held while it waits, or another page could take its request. Only
    // when the browser signs: nobody else has any to carry.
    let mut requests = Some(app.signer.requests.lock().await).filter(|r| r.is_some());
    loop {
        let next_request = async {
            match requests.as_mut().and_then(|r| r.as_mut()) {
                Some(rx) => rx.recv().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = &mut gone => return signed_out(),
            Some(req) = next_request => {
                drop(requests);
                app.signer.park(req.id, flow);
                return carry(app, req);
            }
            step = step(&mut flow) => match step {
                Some(Step::Done(res)) => return res,
                Some(Step::Ended(outcome)) => {
                    drop(requests);
                    let (Flow::Publish(_, render)
                    | Flow::Schedule(_, render)
                    | Flow::Zap(_, render)
                    | Flow::Dms(_, render)) = flow
                    else {
                        unreachable!("only publishing ends")
                    };
                    return render(app, outcome);
                }
                Some(Step::Held { token, hold_secs }) => {
                    drop(requests);
                    let Flow::Publish(rx, render) = flow else { unreachable!("only posts are held") };
                    return render(app, Outcome::Held { token, hold_secs, rx });
                }
                Some(Step::SignedIn(pk)) => {
                    drop(requests);
                    let browser = matches!(flow, Flow::Connect(_, true));
                    return login::signed_in(app, pk, browser).await;
                }
                Some(Step::Wait { uri, auth_url }) => {
                    drop(requests);
                    let Flow::Connect(rx, _) = flow else { unreachable!("only sign-ins wait") };
                    let page = login::waiting_page(uri.as_deref(), auth_url.as_deref());
                    *app.signer.waiting_login.lock().await = Some(login::Waiting { rx, uri, auth_url });
                    return page;
                }
                None => {}
            },
            () = async {
                tokio::select! {
                    _ = &mut stop => {}
                    _ = &mut replaced => {}
                }
            } => {
                return match flow {
                    Flow::Connect(rx, _) => {
                        *app.signer.waiting_login.lock().await = Some(login::Waiting { rx, uri: None, auth_url: None });
                        login::still_waiting()
                    }
                    Flow::Publish(_, render)
                    | Flow::Schedule(_, render)
                    | Flow::Dms(_, render) => render(app, Outcome::Slow),
                    Flow::Zap(mut zap, render) => render(app, zap.out_of_time()),
                    Flow::Work(_, late) => late(app),
                };
            }
        }
    }
}

/// For a page whose account signed out while it waited.
fn signed_out() -> Response {
    let mut res = (StatusCode::UNAUTHORIZED, "Sign in first.").into_response();
    res.headers_mut()
        .insert("H-Redirect", HeaderValue::from_static("/login"));
    res
}

/// One event from the flow; `Some` when it's finished.
pub async fn step(flow: &mut Flow) -> Option<Step> {
    match flow {
        Flow::Connect(rx, _) => login::connect_step(rx.recv().await),
        Flow::Work(work, _) => Some(Step::Done(work.as_mut().await)),
        Flow::Publish(rx, _) => match rx.recv().await {
            Some(PublishEvent::Held {
                token, hold_secs, ..
            }) => Some(Step::Held { token, hold_secs }),
            Some(PublishEvent::Committed { .. }) => Some(Step::Ended(Outcome::Done)),
            Some(PublishEvent::Failed { error, .. }) => Some(Step::Ended(Outcome::Failed(error))),
            Some(PublishEvent::Undone { .. }) => Some(Step::Ended(Outcome::Undone)),
            Some(PublishEvent::Uploaded { url, imeta }) => {
                Some(Step::Ended(Outcome::Uploaded { url, imeta }))
            }
            Some(_) => None,
            // The action ended without publishing: nothing needed changing.
            None => Some(Step::Ended(Outcome::Done)),
        },
        Flow::Zap(wait, _) => {
            let ev = wait.rx.recv().await;
            wait.take(ev).map(Step::Ended)
        }
        // The conversations come twice, from memory and after the sync;
        // the page shows the mailbox once the sync ends.
        Flow::Dms(rx, _) => match rx.recv().await {
            Some(DmEvent::Failed(error)) => Some(Step::Ended(Outcome::Failed(error))),
            Some(DmEvent::Conversations(_)) => None,
            None => Some(Step::Ended(Outcome::Done)),
        },
        Flow::Schedule(rx, _) => match rx.recv().await {
            Some(ScheduleEvent::Scheduled { scheduled_at, .. }) => {
                Some(Step::Ended(Outcome::Scheduled { at: scheduled_at }))
            }
            Some(ScheduleEvent::Failed { error }) => Some(Step::Ended(Outcome::Failed(error))),
            None => Some(Step::Ended(Outcome::Failed(
                "Scheduling stopped before it finished.".into(),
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
        BrowserOp::Nip04Decrypt { peer, payload } => (
            "nip04_decrypt",
            serde_json::json!({ "pubkey": peer.to_hex(), "ciphertext": payload }),
        ),
        BrowserOp::Nip44DecryptBatch(items) => ("nip44_decrypt_batch", batch_body(items)),
        BrowserOp::Nip04DecryptBatch(items) => ("nip04_decrypt_batch", batch_body(items)),
    };
    if let Some(b) = app.signer.browser.lock().unwrap().as_mut() {
        b.ops.insert(req.id, method);
    }
    sign_request(&format!("/signer/{}", req.id), method, &body)
}

/// A batch request's body, as hext.js's `*_batch` methods take it.
fn batch_body(items: &[(nostr::prelude::PublicKey, String)]) -> serde_json::Value {
    serde_json::json!({
        "items": items
            .iter()
            .map(|(peer, payload)| serde_json::json!({ "pubkey": peer.to_hex(), "ciphertext": payload }))
            .collect::<Vec<_>>(),
    })
}

/// Read the browser's answer to a request of `method`: a signed event as
/// it is, a batch as its results array, anything else as its result.
fn read_answer(method: &str, text: String) -> Result<String, String> {
    if method == "sign_event" {
        return Ok(text);
    }
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|_| "the browser's answer wasn't JSON".to_owned())?;
    if method.ends_with("_batch") {
        return match v.get("results") {
            Some(r @ serde_json::Value::Array(_)) => Ok(r.to_string()),
            _ => Err(v
                .get("error")
                .and_then(|e| e.as_str())
                .unwrap_or("the browser sent no results")
                .to_owned()),
        };
    }
    match (
        v.get("result").and_then(|r| r.as_str()),
        v.get("error").and_then(|e| e.as_str()),
    ) {
        (Some(r), _) => Ok(r.to_owned()),
        (None, Some(e)) => Err(e.to_owned()),
        _ => Err("the browser sent no result".to_owned()),
    }
}

/// The wire contract's "please sign this" (0.7's `sendSignRequest`): the
/// JSON is escaped so no `<`, `>` or `&` reaches a client that parses it as
/// HTML.
pub fn sign_request(continuation: &str, method: &str, body: &serde_json::Value) -> Response {
    let json = body
        .to_string()
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e");
    let mut res = shell::secure((StatusCode::OK, json).into_response());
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
    // No placement headers here: hext.js takes every sign request before
    // helm.js swaps, and helm.js keeps a response's H-Reswap for the
    // answer hext.js swaps in after signing. A "none" here hid every
    // signed answer, so a post's status line and Undo never showed.
    res
}

/// The browser's answer to request `id`. Resumes whatever action asked.
pub async fn answer(State(app): State<Shared>, Path(id): Path<u64>, body: Bytes) -> Response {
    let (signer, method) = {
        let mut guard = app.signer.browser.lock().unwrap();
        let Some(b) = guard.as_mut() else {
            return StatusCode::CONFLICT.into_response();
        };
        (Arc::clone(&b.signer), b.ops.remove(&id))
    };
    let text = String::from_utf8_lossy(&body).into_owned();
    let Some(method) = method else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let answer = read_answer(method, text);
    signer.resolve(id, answer);
    // Only by the answer it waits for: other pages carry requests too.
    match app.signer.unpark(id) {
        Some(Parked {
            since,
            flow: Flow::Work(_, late),
        }) if since.elapsed() > PARKED_LASTS => late(&app),
        Some(parked) => drive(&app, parked.flow).await,
        // A request no page started: nothing to show.
        None => no_swap(),
    }
}

/// The poll's turn: a waiting request no action is carrying, if any.
pub async fn next(State(app): State<Shared>) -> Response {
    // An action that's waiting carries its own requests.
    let Ok(mut requests) = app.signer.requests.try_lock() else {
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

pub fn no_swap() -> Response {
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut()
        .insert("H-Reswap", HeaderValue::from_static("none"));
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two tabs can each have a prompt open, answered in any order.
    #[test]
    fn an_answer_resumes_only_its_own_action() {
        let hub = Hub::default();
        let work = || {
            let res = || StatusCode::OK.into_response();
            Flow::Work(Box::pin(async move { res() }), Box::new(move |_| res()))
        };
        hub.park(1, work());
        hub.park(2, work());
        assert!(hub.unpark(3).is_none());
        assert!(hub.unpark(1).is_some());
        assert!(hub.unpark(1).is_none(), "once");
        assert!(hub.unpark(2).is_some());
    }

    fn zap_of(people: usize) -> ZapWait {
        ZapWait::new(mpsc::unbounded_channel().1, people)
    }

    fn paid() -> Option<WalletEvent> {
        Some(WalletEvent::ZapPaid {
            note: "n".into(),
            req: "r".into(),
            msat: 1,
        })
    }

    fn unpaid() -> Option<WalletEvent> {
        Some(WalletEvent::ZapFailed {
            note: "n".into(),
            reason: "their Lightning wallet didn't answer".into(),
        })
    }

    fn unknown() -> Option<WalletEvent> {
        Some(WalletEvent::ZapUncertain {
            note: "n".into(),
            req: "r".into(),
            msat: 1,
        })
    }

    /// Only a zap that paid nobody may come back to the sheet to be sent
    /// again.
    #[test]
    fn a_zap_failed_only_when_nothing_was_paid() {
        assert!(matches!(zap_of(1).take(paid()), Some(Outcome::Done)));
        assert!(matches!(zap_of(1).take(unpaid()), Some(Outcome::Failed(_))));
        assert!(matches!(
            zap_of(1).take(unknown()),
            Some(Outcome::Unsure(_))
        ));
        // It stopped without a word: it may have paid.
        assert!(matches!(zap_of(1).take(None), Some(Outcome::Unsure(_))));
        let busy = WalletEvent::ZapBusy { note: "n".into() };
        assert!(matches!(
            zap_of(1).take(Some(busy)),
            Some(Outcome::Failed(_))
        ));
    }

    #[test]
    fn a_split_zap_waits_for_everyone() {
        let mut z = zap_of(2);
        assert!(z.take(paid()).is_none());
        assert!(matches!(z.take(paid()), Some(Outcome::Done)));

        let mut z = zap_of(2);
        assert!(z.take(unpaid()).is_none());
        assert!(matches!(z.take(unpaid()), Some(Outcome::Failed(_))));

        for events in [[paid(), unpaid()], [unpaid(), paid()]] {
            let mut z = zap_of(2);
            let [first, second] = events;
            assert!(z.take(first).is_none());
            let Some(Outcome::Unsure(why)) = z.take(second) else {
                panic!("some of it was paid");
            };
            assert_eq!(
                why,
                "1 of the 2 people in this split was paid. Their Lightning wallet didn't answer. Check your wallet before you try again."
            );
        }

        let mut z = zap_of(2);
        assert!(z.take(unpaid()).is_none());
        let Some(Outcome::Unsure(why)) = z.take(unknown()) else {
            panic!("one may have been paid");
        };
        assert!(why.starts_with(
            "0 of the 2 people in this split were paid. Your wallet didn't say about 1. Their"
        ));

        // Stopped after the second of three: not "may still go through".
        let mut z = zap_of(3);
        assert!(z.take(paid()).is_none() && z.take(unpaid()).is_none());
        assert!(matches!(z.out_of_time(), Outcome::Unsure(_)));
        assert!(matches!(zap_of(3).out_of_time(), Outcome::Slow));
    }

    #[test]
    fn a_batch_answer_hands_the_core_its_results() {
        let got = read_answer(
            "nip44_decrypt_batch",
            r#"{"results":[{"ok":true,"value":"hi"},{"ok":false}]}"#.into(),
        );
        assert_eq!(got.unwrap(), r#"[{"ok":true,"value":"hi"},{"ok":false}]"#);
        assert!(read_answer("nip04_decrypt_batch", r#"{"error":"denied"}"#.into()).is_err());
        assert_eq!(
            read_answer("nip04_decrypt", r#"{"result":"x"}"#.into()).unwrap(),
            "x"
        );
        assert_eq!(read_answer("sign_event", "{}".into()).unwrap(), "{}");
    }
}
