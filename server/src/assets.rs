//! Static files, built into the binary so the server ships as one file:
//! the stylesheet, helm.js and hext.js, and the fonts. All same-origin,
//! which the CSP requires.

use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

/// The server's version, for its start-up line.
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

/// A file's address: `/assets/<file>?v=<hash of its contents>`. The
/// address changes whenever the file does, not only with the version, so
/// the long cache below never keeps an old stylesheet after an update.
pub fn url(file: &str) -> String {
    static HASHES: std::sync::OnceLock<Vec<(&'static str, String)>> = std::sync::OnceLock::new();
    let hashes = HASHES.get_or_init(|| {
        use sha2::{Digest, Sha256};
        FILES
            .iter()
            .map(|(name, _, bytes)| {
                let hash: String = Sha256::digest(bytes)[..6]
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                (*name, hash)
            })
            .collect()
    });
    match hashes.iter().find(|(name, _)| *name == file) {
        Some((_, hash)) => format!("/assets/{file}?v={hash}"),
        None => format!("/assets/{file}"),
    }
}

pub async fn serve(Path(path): Path<String>) -> Response {
    let Some((_, mime, bytes)) = FILES.iter().find(|(name, _, _)| *name == path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut res = bytes.into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    // Pages ask for each file by its contents' hash, so a long cache is safe.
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

#[cfg(test)]
mod tests {
    #[test]
    fn a_file_is_asked_for_by_its_contents() {
        let css = super::url("satori.css");
        assert!(css.starts_with("/assets/satori.css?v="), "{css}");
        assert_eq!(css.len(), "/assets/satori.css?v=".len() + 12);
        assert_ne!(css, super::url("helm.js").replace("helm.js", "satori.css"));
    }
}
