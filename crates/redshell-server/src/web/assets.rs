//! The PWA, embedded in the binary at build time (see `build.rs`), and the
//! security headers every response carries.

use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::Embed;
use tower_http::set_header::SetResponseHeaderLayer;

#[derive(Embed)]
#[folder = "$REDSHELL_WEB_DIST"]
struct Pwa;

/// Scripts, styles and connections only from this origin; no inline script,
/// no plugins, no framing. Inline styles are allowed: terminal renderers
/// (xterm.js) size their elements with them.
pub const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
    img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; worker-src 'self'; \
    manifest-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'";

/// Header layers for every response; HSTS too when clients reach the
/// server over https, itself or through a proxy. HSTS leaves out
/// `includeSubDomains`: the server's name is often one of many under a
/// domain it does not own (a tailnet, a company domain) whose other hosts
/// may still serve plain http.
pub fn security_headers(https: bool) -> Vec<SetResponseHeaderLayer<HeaderValue>> {
    let mut headers = vec![
        (header::CONTENT_SECURITY_POLICY, CSP),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ];
    if https {
        headers.push((header::STRICT_TRANSPORT_SECURITY, "max-age=31536000"));
    }
    headers
        .into_iter()
        .map(|(name, value): (HeaderName, &'static str)| {
            SetResponseHeaderLayer::if_not_present(name, HeaderValue::from_static(value))
        })
        .collect()
}

/// Serves a file of the PWA. Any other path gets `index.html`, so the
/// app's own routes (`/s/<id>`, `/hosts/box.lan`) load it: a path without
/// a file extension, or one a browser navigates to (it accepts HTML). A
/// missing script or image stays a 404.
pub async fn serve(method: Method, uri: Uri, headers: HeaderMap) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    let file_like = path.rsplit('/').next().is_some_and(|name| name.contains('.'));
    let navigation =
        headers.get(header::ACCEPT).and_then(|a| a.to_str().ok()).is_some_and(|accept| accept.contains("text/html"));
    match Pwa::get(path) {
        Some(file) => respond(path, file, &headers),
        None if file_like && !navigation => StatusCode::NOT_FOUND.into_response(),
        None => match Pwa::get("index.html") {
            Some(index) => respond("index.html", index, &headers),
            None => StatusCode::NOT_FOUND.into_response(),
        },
    }
}

fn respond(path: &str, file: rust_embed::EmbeddedFile, request: &HeaderMap) -> Response {
    let etag = format!("\"{}\"", hex(&file.metadata.sha256_hash()[..16]));
    let cache = if path.starts_with("assets/") {
        // Vite puts content hashes in these names.
        "public, max-age=31536000, immutable"
    } else {
        // index.html, the service worker, the manifest: always revalidated.
        "no-cache"
    };
    let mut headers = HeaderMap::new();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    if let Ok(etag) = HeaderValue::from_str(&etag) {
        headers.insert(header::ETAG, etag);
    }
    if request.get(header::IF_NONE_MATCH).is_some_and(|v| v.as_bytes() == etag.as_bytes()) {
        return (StatusCode::NOT_MODIFIED, headers).into_response();
    }
    if let Ok(mime) = HeaderValue::from_str(file.metadata.mimetype()) {
        headers.insert(header::CONTENT_TYPE, mime);
    }
    (headers, file.data.into_owned()).into_response()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
