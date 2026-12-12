//! Form posts in either encoding. A plain browser form sends
//! `application/x-www-form-urlencoded`, but helm.js posts a form's
//! `FormData`, which the browser sends as `multipart/form-data`. Both carry
//! the same fields, so both read into the same struct: a multipart body's
//! text fields are re-encoded and read by axum's own `Form`, so the two
//! can't disagree about how a field parses.

use axum::body::Body;
use axum::extract::{FromRequest, Multipart, Request};
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;

pub struct Form<T>(pub T);

impl<T, S> FromRequest<S> for Form<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let multipart = req
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.starts_with("multipart/form-data"));
        let req = if multipart {
            let (parts, body) = req.into_parts();
            let encoded = urlencoded(Request::from_parts(parts.clone(), body), state).await?;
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
