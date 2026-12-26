//! Who may use this server, and which browsers are signed in.
//!
//! **The owner lock**, as in 0.7 (`src/access.ts`): `SATORI_OWNER` names the
//! accounts that may sign in (npub or hex, separated by commas or spaces).
//! Without it, the first account to sign in claims the server, and the
//! claim is kept in `web-owner.json` in the data folder.
//!
//! **Sessions:** signing in gives the browser an `HttpOnly`, `SameSite=Lax`
//! cookie holding a random token. The server keeps only the token's
//! SHA-256, in `web-sessions.json` (0600), so a copy of the data folder
//! doesn't sign anyone in, and sessions survive a restart. One account at a
//! time: signing out ends every session, because the account itself signs
//! out of the core.
//!
//! **Cross-site requests:** every POST must come from this origin, judged by
//! the `Origin` header (or `Sec-Fetch-Site` when a browser sends no
//! `Origin`, or says "null"). Cross-site form posts are refused before any
//! handler runs.

use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use nostr::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::state::Shared;

const COOKIE: &str = "satori_sid";
/// Thirty days, renewed each time the browser signs in.
const SESSION_DAYS: u64 = 30;

pub fn data_file(name: &str) -> PathBuf {
    satori_core::config::data_dir().join(name)
}

/// Write a small file readable only by this user: a fresh 0600 file renamed
/// over the old one, so a planted link is never followed.
pub fn write_private(path: &PathBuf, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(text.as_bytes())?;
    drop(f);
    std::fs::rename(&tmp, path)
}

fn now() -> u64 {
    Timestamp::now().as_secs()
}

// --- the owner lock ---------------------------------------------------------

pub struct Owner {
    /// From `SATORI_OWNER`; when set, the claim file is ignored.
    configured: Vec<PublicKey>,
    claimed: std::sync::Mutex<Option<PublicKey>>,
}

#[derive(Serialize, Deserialize)]
struct OwnerFile {
    owner: String,
    at: u64,
}

impl Owner {
    pub fn load() -> Self {
        let configured: Vec<PublicKey> = std::env::var("SATORI_OWNER")
            .unwrap_or_default()
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .filter_map(|s| match PublicKey::parse(s) {
                Ok(pk) => Some(pk),
                Err(_) => {
                    eprintln!("[web] SATORI_OWNER: not a public key, ignored: {s}");
                    None
                }
            })
            .collect();
        let claimed = std::fs::read_to_string(data_file("web-owner.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<OwnerFile>(&t).ok())
            .and_then(|f| PublicKey::parse(&f.owner).ok());
        Self {
            configured,
            claimed: std::sync::Mutex::new(claimed),
        }
    }

    /// May this account sign in? On a server nobody has claimed, the first
    /// account claims it.
    pub fn admit(&self, pk: &PublicKey) -> bool {
        if !self.configured.is_empty() {
            return self.configured.contains(pk);
        }
        let mut claimed = self.claimed.lock().unwrap();
        match *claimed {
            Some(owner) => owner == *pk,
            None => {
                let file = OwnerFile {
                    owner: pk.to_hex(),
                    at: now(),
                };
                if let Err(e) = write_private(
                    &data_file("web-owner.json"),
                    &serde_json::to_string(&file).unwrap(),
                ) {
                    eprintln!("[web] couldn't save the owner claim: {e}");
                }
                *claimed = Some(*pk);
                true
            }
        }
    }
}

/// `SATORI_HTTPS`: the server sits behind HTTPS.
pub fn behind_https() -> bool {
    matches!(
        std::env::var("SATORI_HTTPS").as_deref(),
        Ok("1" | "true" | "yes")
    )
}

// --- sessions ----------------------------------------------------------------

pub struct Sessions {
    /// SHA-256 of each token → when it expires.
    live: std::sync::Mutex<HashMap<String, u64>>,
    /// Add `Secure` to the cookie (the server sits behind HTTPS).
    secure: bool,
}

impl Sessions {
    pub fn load(secure: bool) -> Self {
        let live: HashMap<String, u64> = std::fs::read_to_string(data_file("web-sessions.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let s = Self {
            live: std::sync::Mutex::new(live),
            secure,
        };
        s.prune();
        s
    }

    fn hash(token: &str) -> String {
        let digest = Sha256::digest(token.as_bytes());
        digest.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn save(&self, live: &HashMap<String, u64>) {
        if let Err(e) = write_private(
            &data_file("web-sessions.json"),
            &serde_json::to_string(live).unwrap(),
        ) {
            eprintln!("[web] couldn't save sessions: {e}");
        }
    }

    fn prune(&self) {
        let mut live = self.live.lock().unwrap();
        let before = live.len();
        let t = now();
        live.retain(|_, expires| *expires > t);
        if live.len() != before {
            self.save(&live);
        }
    }

    /// Start a session; returns the `Set-Cookie` value for the browser.
    pub fn start(&self) -> HeaderValue {
        let token = format!(
            "{:032x}{:032x}",
            rand::random::<u128>(),
            rand::random::<u128>()
        );
        let mut live = self.live.lock().unwrap();
        live.insert(Self::hash(&token), now() + SESSION_DAYS * 86_400);
        self.save(&live);
        self.cookie(&token, SESSION_DAYS * 86_400)
    }

    pub fn valid(&self, headers: &HeaderMap) -> bool {
        let Some(token) = cookie(headers, COOKIE) else {
            return false;
        };
        self.live
            .lock()
            .unwrap()
            .get(&Self::hash(&token))
            .is_some_and(|expires| *expires > now())
    }

    /// Sign every browser out; returns the cookie that clears this one.
    pub fn end_all(&self) -> HeaderValue {
        let mut live = self.live.lock().unwrap();
        live.clear();
        self.save(&live);
        self.cookie("", 0)
    }

    fn cookie(&self, token: &str, max_age: u64) -> HeaderValue {
        let secure = if self.secure { "; Secure" } else { "" };
        HeaderValue::from_str(&format!(
            "{COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}"
        ))
        .expect("cookie is ascii")
    }
}

fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_owned())
}

// --- the gate ----------------------------------------------------------------

/// Paths anyone may open: the sign-in pages and the static files.
fn public(path: &str) -> bool {
    path == "/login" || path.starts_with("/login/") || path.starts_with("/assets/")
}

/// Same-origin check for anything that changes state. A GET that saves
/// something (a column's source) asks it too.
pub fn same_origin(headers: &HeaderMap) -> bool {
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    let site = headers.get("sec-fetch-site").and_then(|s| s.to_str().ok());
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|o| o.to_str().ok()) {
        // Our own forms say "null" when helm.js didn't load, because of the
        // page's referrer policy. No page can set the other header itself.
        // Browsers leave it out over plain http, so there they're refused.
        if origin == "null" {
            return site == Some("same-origin");
        }
        let origin_host = origin.split("://").nth(1);
        return host.is_some() && origin_host == host;
    }
    match site {
        Some(site) => site == "same-origin" || site == "none",
        // Neither header: not a browser that could be tricked into the
        // request (curl, scripts on this machine).
        None => true,
    }
}

pub async fn gate(State(app): State<Shared>, req: Request, next: Next) -> Response {
    if req.method() != Method::GET && req.method() != Method::HEAD && !same_origin(req.headers()) {
        return (StatusCode::FORBIDDEN, "Cross-site request refused.").into_response();
    }
    let path = req.uri().path();
    // A session needs a signed-in account behind it. A browser extension's
    // sign-in ends when the server restarts (the extension can't be asked
    // to resume), so a cookie alone isn't enough.
    if public(path) || (app.sessions.valid(req.headers()) && app.core.pubkey().is_some()) {
        return next.run(req).await;
    }
    if crate::shell::is_helm_request(req.headers()) {
        // helm.js follows this with a full page load, instead of swapping
        // the sign-in page into a piece of the current one.
        let mut res = (StatusCode::UNAUTHORIZED, "Sign in first.").into_response();
        res.headers_mut()
            .insert("H-Redirect", HeaderValue::from_static("/login"));
        return res;
    }
    if req.method() == Method::GET {
        Redirect::to("/login").into_response()
    } else {
        (StatusCode::UNAUTHORIZED, "Sign in first.").into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(
                axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        h
    }

    #[test]
    fn same_origin_needs_a_matching_origin() {
        assert!(same_origin(&headers(&[
            ("host", "127.0.0.1:8137"),
            ("origin", "http://127.0.0.1:8137")
        ])));
        assert!(!same_origin(&headers(&[
            ("host", "127.0.0.1:8137"),
            ("origin", "https://evil.example")
        ])));
        assert!(!same_origin(&headers(&[
            ("host", "127.0.0.1:8137"),
            ("origin", "null")
        ])));
        let null_from = |site| {
            same_origin(&headers(&[
                ("host", "127.0.0.1:8137"),
                ("origin", "null"),
                ("sec-fetch-site", site),
            ]))
        };
        assert!(null_from("same-origin"));
        assert!(!null_from("cross-site") && !null_from("same-site") && !null_from("none"));
        assert!(!same_origin(&headers(&[
            ("host", "127.0.0.1:8137"),
            ("sec-fetch-site", "cross-site")
        ])));
        assert!(same_origin(&headers(&[
            ("host", "127.0.0.1:8137"),
            ("sec-fetch-site", "same-origin")
        ])));
    }

    #[test]
    fn reads_the_session_cookie() {
        let h = headers(&[("cookie", "theme=dark; satori_sid=abc123; x=y")]);
        assert_eq!(cookie(&h, COOKIE).as_deref(), Some("abc123"));
        assert_eq!(cookie(&headers(&[("cookie", "other=1")]), COOKIE), None);
    }

    #[test]
    fn only_the_sign_in_pages_and_assets_are_public() {
        assert!(public("/login") && public("/login/nip07") && public("/assets/satori.css"));
        assert!(!public("/") && !public("/signer/1") && !public("/img") && !public("/loginx"));
    }
}
