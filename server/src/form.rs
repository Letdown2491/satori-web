//! Form posts in either encoding. A plain browser form sends
//! `application/x-www-form-urlencoded`, but helm.js posts a form's
//! `FormData`, which the browser sends as `multipart/form-data`. Both carry
//! the same fields, so both read into the same struct: a multipart body's
//! text fields are re-encoded and read by axum's own `Form`, so the two
//! can't disagree about how a field parses.
//!
//! A form with a private key in it is refused here, for every page at once:
//! Satori never asks for one, so it's a mistake, and posting it can't be
//! undone.

use axum::body::Body;
use axum::body::Bytes;
use axum::extract::{FromRequest, Multipart, Request};
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use maud::html;
use satori_core::tripwire::has_private_key;
use serde::de::DeserializeOwned;

use crate::{pages, shell};

pub struct Form<T>(pub T);

impl<T, S> FromRequest<S> for Form<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let kind = req
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        let multipart = kind.starts_with("multipart/form-data");
        let form = multipart || kind.starts_with("application/x-www-form-urlencoded");
        let req = if form {
            let (parts, body) = req.into_parts();
            let whole = Request::from_parts(parts.clone(), body);
            let encoded = if multipart {
                Bytes::from(urlencoded(whole, state).await?)
            } else {
                Bytes::from_request(whole, state)
                    .await
                    .map_err(IntoResponse::into_response)?
            };
            let fields: Vec<(String, String)> =
                serde_urlencoded::from_bytes(&encoded).unwrap_or_default();
            if fields.iter().any(|(_, value)| has_private_key(value)) {
                return Err(private_key(&parts));
            }
            let mut req = Request::from_parts(parts, Body::from(encoded));
            req.headers_mut().insert(
                CONTENT_TYPE,
                HeaderValue::from_static("application/x-www-form-urlencoded"),
            );
            req
        } else {
            req
        };
        axum::extract::Form::<T>::from_request(req, state)
            .await
            .map(|axum::extract::Form(v)| Form(v))
            .map_err(IntoResponse::into_response)
    }
}

/// The answer to a form with a private key in it. What was typed stays in
/// the page (or a Back away) to be taken out, and isn't repeated here.
fn private_key(parts: &axum::http::request::Parts) -> Response {
    const WHAT: &str = "That looks like a private key (nsec…), so nothing was saved or sent. Take it out, and never share it with anyone.";
    if parts.uri.path().starts_with("/login") {
        return pages::login::refused(
            "That looks like a private key (nsec…). Satori never needs it. Paste a bunker link from your signer app instead.",
        );
    }
    if !shell::is_helm_request(&parts.headers) {
        return shell::bare(
            "Private key",
            html! {
                main class="signin" {
                    p class="notice error" role="alert" { (WHAT) }
                    p { "Go back in your browser to change what you wrote." }
                }
            },
        );
    }
    // A saving draft lands here too, so the warning shows soon after the
    // key is pasted, before Post is pressed.
    let mut res = shell::fragment(html! {
        div id="toast" class="toast note-toast error" role="alert"
            h-get="/toast" h-trigger="load delay:10s" h-target="#toast" h-swap="outer" { (WHAT) }
    });
    let h = res.headers_mut();
    h.insert("H-Retarget", HeaderValue::from_static("#toast"));
    h.insert("H-Reswap", HeaderValue::from_static("outer"));
    res
}

/// A multipart body's text fields, URL-encoded. File fields are left out:
/// helm.js sends every field of the form, and the compose form's file
/// field belongs to its Attach button (`/upload`, which reads files
/// itself), not to Post.
async fn urlencoded<S: Send + Sync>(req: Request, state: &S) -> Result<String, Response> {
    let bad = |e: String| (StatusCode::BAD_REQUEST, e).into_response();
    let mut mp = Multipart::from_request(req, state)
        .await
        .map_err(IntoResponse::into_response)?;
    let mut pairs: Vec<(String, String)> = Vec::new();
    while let Some(field) = mp.next_field().await.map_err(|e| bad(e.body_text()))? {
        if field.file_name().is_some() {
            continue;
        }
        let Some(name) = field.name().map(str::to_owned) else {
            continue;
        };
        let value = field.text().await.map_err(|e| bad(e.body_text()))?;
        pairs.push((name, value));
    }
    serde_urlencoded::to_string(&pairs).map_err(|e| bad(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize, Debug, PartialEq)]
    struct Fields {
        content: String,
        add: bool,
    }

    async fn read(content_type: &str, body: &str) -> Result<Fields, StatusCode> {
        let req = Request::builder()
            .method("POST")
            .header(CONTENT_TYPE, content_type)
            .body(Body::from(body.to_owned()))
            .unwrap();
        Form::<Fields>::from_request(req, &())
            .await
            .map(|Form(f)| f)
            .map_err(|r| r.status())
    }

    #[tokio::test]
    async fn both_encodings_read_the_same_fields() {
        let plain = read(
            "application/x-www-form-urlencoded",
            "content=%F0%9F%9A%80+%26+more&add=true",
        )
        .await;
        assert_eq!(
            plain,
            Ok(Fields {
                content: "🚀 & more".into(),
                add: true
            })
        );
        let multi = read(
            "multipart/form-data; boundary=XyZ",
            "--XyZ\r\nContent-Disposition: form-data; name=\"content\"\r\n\r\n🚀 & more\r\n\
             --XyZ\r\nContent-Disposition: form-data; name=\"add\"\r\n\r\ntrue\r\n--XyZ--\r\n",
        )
        .await;
        assert_eq!(
            multi,
            Ok(Fields {
                content: "🚀 & more".into(),
                add: true
            })
        );
    }

    #[tokio::test]
    async fn a_private_key_never_reaches_a_page() {
        use nostr::prelude::{Keys, ToBech32};
        let key = Keys::generate().secret_key().to_bech32().unwrap();
        let body = format!("content=look%3A+{key}%0A&add=true");
        let multi = format!(
            "--XyZ\r\nContent-Disposition: form-data; name=\"content\"\r\n\r\nlook: {key}\r\n\
             --XyZ\r\nContent-Disposition: form-data; name=\"add\"\r\n\r\ntrue\r\n--XyZ--\r\n"
        );
        for (path, helm, says) in [
            ("/post", "true", "toast"),
            ("/post", "", "Go back in your browser"),
            ("/login", "", "bunker link"),
        ] {
            for (kind, body) in [
                ("application/x-www-form-urlencoded", &body),
                ("multipart/form-data; boundary=XyZ", &multi),
            ] {
                let req = Request::builder()
                    .method("POST")
                    .uri(path)
                    .header(CONTENT_TYPE, kind)
                    .header("h-request", helm)
                    .body(Body::from(body.clone()))
                    .unwrap();
                let Err(res) = Form::<Fields>::from_request(req, &()).await else {
                    panic!("{path} read a private key");
                };
                let to_toast = res
                    .headers()
                    .get("H-Retarget")
                    .is_some_and(|t| t == "#toast");
                assert_eq!(to_toast, helm == "true");
                let page = axum::body::to_bytes(res.into_body(), usize::MAX)
                    .await
                    .unwrap();
                let page = String::from_utf8(page.to_vec()).unwrap();
                assert!(page.contains(says), "{path} {page}");
                assert!(!page.contains(&key));
            }
        }
    }

    #[tokio::test]
    async fn a_file_field_is_left_for_the_upload_route() {
        let got = read(
            "multipart/form-data; boundary=XyZ",
            "--XyZ\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.png\"\r\n\r\nPNG\r\n\
             --XyZ\r\nContent-Disposition: form-data; name=\"content\"\r\n\r\nhi\r\n\
             --XyZ\r\nContent-Disposition: form-data; name=\"add\"\r\n\r\nfalse\r\n--XyZ--\r\n",
        )
        .await;
        assert_eq!(
            got,
            Ok(Fields {
                content: "hi".into(),
                add: false
            })
        );
    }
}
