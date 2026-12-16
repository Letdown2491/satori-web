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
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use satori_core::browser_signer::{BrowserOp, BrowserRequest, BrowserSigner};
use satori_core::manager::{
    ConnectRx, DmEvent, PublishEvent, PublishRx, ScheduleEvent, WalletResultRx,
};
use satori_core::wallet::WalletEvent;
use tokio::sync::{Mutex, mpsc};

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
    /// The action a signer request interrupted; the answer resumes it.
    interrupted: Mutex<Option<Flow>>,
    /// A sign-in still waiting for the user's signer app.
    pub waiting_login: Mutex<Option<login::Waiting>>,
}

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
    Zap(WalletResultRx, Render),
    /// Opening new direct messages: the browser decrypts them in batches.
    Dms(mpsc::UnboundedReceiver<DmEvent>, Render),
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

/// Start a zap and wait for the wallet's answer, carrying signer requests.
pub async fn zap(app: &App, rx: WalletResultRx, render: Render) -> Response {
    drive(app, Flow::Zap(rx, render)).await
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
        *self.requests.lock().await = Some(requests);
        *self.browser.lock().unwrap() = Some(Browser {
            signer,
            ops: HashMap::new(),
        });
        *self.interrupted.lock().await = None;
    }

    pub async fn unlink(&self) {
        *self.requests.lock().await = None;
        *self.browser.lock().unwrap() = None;
        *self.interrupted.lock().await = None;
        *self.waiting_login.lock().await = None;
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
    let mut requests = app.signer.requests.lock().await;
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
                *app.signer.interrupted.lock().await = Some(flow);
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
            _ = &mut stop => {
                return match flow {
                    Flow::Connect(rx, _) => {
                        *app.signer.waiting_login.lock().await = Some(login::Waiting { rx, uri: None, auth_url: None });
                        login::still_waiting()
                    }
                    Flow::Publish(_, render)
                    | Flow::Schedule(_, render)
                    | Flow::Zap(_, render)
                    | Flow::Dms(_, render) => render(app, Outcome::Slow),
                };
            }
        }
    }
}

/// One event from the flow; `Some` when it's finished.
pub async fn step(flow: &mut Flow) -> Option<Step> {
    match flow {
        Flow::Connect(rx, _) => login::connect_step(rx.recv().await),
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
        Flow::Zap(rx, _) => match rx.recv().await {
            Some(WalletEvent::ZapPaid { .. }) => Some(Step::Ended(Outcome::Done)),
            Some(WalletEvent::ZapFailed { reason, .. }) => {
                Some(Step::Ended(Outcome::Failed(reason)))
            }
            Some(WalletEvent::ZapUncertain { .. }) => Some(Step::Ended(Outcome::Failed(
                "The wallet didn't say whether it paid. Check it before you try again.".into(),
            ))),
            Some(_) => None,
            None => Some(Step::Ended(Outcome::Failed(
                "The zap stopped before the wallet answered.".into(),
            ))),
        },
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
    // Taken in its own statement: a guard in the match would stay locked
    // while the flow runs, and its next request would wait on it forever.
    let interrupted = app.signer.interrupted.lock().await.take();
    match interrupted {
        Some(flow) => drive(&app, flow).await,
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
    use super::read_answer;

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
