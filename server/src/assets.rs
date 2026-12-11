//! Static files, built into the binary so the server ships as one file:
//! the stylesheet, helm.js and hext.js, and the fonts. All same-origin,
//! which the CSP requires.

use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

/// Bumped with every release, so browsers fetch the new files. Pages link
/// assets as `/assets/<file>?v=<VERSION>`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const FILES: &[(&str, &str, &[u8])] = &[
    (
        "satori.css",
        "text/css; charset=utf-8",
        include_bytes!("../static/satori.css"),
    ),
    (
        "helm.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../static/helm.js"),
    ),
    (
        "hext.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../static/hext.js"),
    ),
    (
        "fonts/Inter-Regular.woff2",
        "font/woff2",
        include_bytes!("../static/fonts/Inter-Regular.woff2"),
    ),
    (
        "fonts/Inter-Italic.woff2",
        "font/woff2",
        include_bytes!("../static/fonts/Inter-Italic.woff2"),
    ),
    (
        "fonts/Inter-Medium.woff2",
        "font/woff2",
        include_bytes!("../static/fonts/Inter-Medium.woff2"),
    ),
    (
        "fonts/Inter-SemiBold.woff2",
        "font/woff2",
        include_bytes!("../static/fonts/Inter-SemiBold.woff2"),
    ),
    (
        "fonts/SourceSerif4-Semibold.woff2",
        "font/woff2",
        include_bytes!("../static/fonts/SourceSerif4-Semibold.woff2"),
    ),
];

pub fn url(file: &str) -> String {
    format!("/assets/{file}?v={VERSION}")
}

pub async fn serve(Path(path): Path<String>) -> Response {
    let Some((_, mime, bytes)) = FILES.iter().find(|(name, _, _)| *name == path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut res = bytes.into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    // The version query changes with each release, so a long cache is safe.
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=604800, immutable"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    res
}
