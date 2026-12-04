//! Request checks: who the client is, whether a browser request comes from
//! our own pages, and who is signed in.
//!
//! **Origin.** A state-changing request (anything but GET, HEAD and
//! OPTIONS) and the WebSocket upgrade must, when they carry an `Origin`,
//! come from our own pages: exactly `public_url` when that is `https`;
//! otherwise `public_url`, `https://<Host>` when there is no `public_url`,
//! and `http://<Host>` only for a loopback host on a server without TLS of
//! its own. Browsers send `Origin` on all of these, so a missing one with a
//! session cookie is refused as well; clients that are not browsers (the
//! desktop, scripts) send none and authenticate with a bearer token.
//!
//! **`X-RedShell: 1`.** Every state-changing request carries this header,
//! from browsers and other clients alike. A page of another site cannot add
//! it without a CORS preflight, which this server never answers, so even a
//! browser that sends the cookie cross-site (an older one, or a site that
//! counts as the same) cannot change anything.

use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::Shared;
use super::error::Failure;
use crate::auth::{COOKIE, Client, Principal, SESSION_TTL};
use crate::config::ServerConfig;

/// The header every state-changing `/api` request carries, with the value `1`.
pub const CSRF_HEADER: &str = "x-redshell";

impl FromRequestParts<Shared> for Client {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, app: &Shared) -> Result<Self, Self::Rejection> {
        Ok(client(&app.config, parts))
    }
}

/// The client's address: the peer, or what `X-Forwarded-For` says when the
/// peer is a trusted proxy. The hops are read from the right, each added by
/// the one before: trusted proxies are skipped, and the first other address
/// is the client. A hop that does not read as an address stops the walk at
/// the last trusted proxy, since whatever lies left of it was not vouched for.
pub fn client(config: &ServerConfig, parts: &Parts) -> Client {
    let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
    let mut ip = peer.unwrap_or(IpAddr::from([0, 0, 0, 0]));
    if config.trusted_proxies.contains(&ip) {
        let headers: Vec<&str> =
            parts.headers.get_all("x-forwarded-for").iter().filter_map(|v| v.to_str().ok()).collect();
        for hop in headers.iter().rev().flat_map(|v| v.rsplit(',')) {
            let Some(hop) = hop_address(hop) else { break };
            ip = hop;
            if !config.trusted_proxies.contains(&hop) {
                break;
            }
        }
    }
    let user_agent =
        parts.headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).map(|ua| ua.chars().take(200).collect());
    Client { ip: ip.to_string(), user_agent }
}

/// One `X-Forwarded-For` hop: `ip`, `ip:port`, `[v6]` or `[v6]:port`.
fn hop_address(hop: &str) -> Option<IpAddr> {
    let hop = hop.trim();
    if let Ok(ip) = hop.parse() {
        return Some(ip);
    }
    if let Some(bracketed) = hop.strip_prefix('[') {
        let (ip, rest) = bracketed.split_once(']')?;
        return (rest.is_empty() || rest.strip_prefix(':').is_some_and(|p| p.parse::<u16>().is_ok()))
            .then(|| ip.parse().ok())
            .flatten();
    }
    hop.parse::<SocketAddr>().ok().map(|a| a.ip())
}

/// Refuses cross-site state changes; see the module docs.
pub async fn check_origin(State(app): State<Shared>, req: Request, next: Next) -> Response {
    let upgrade = req.headers().get(header::UPGRADE).is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"));
    let changes_state = !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if changes_state || upgrade {
        let host =
            req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).or(req.uri().authority().map(|a| a.as_str()));
        match req.headers().get(header::ORIGIN).map(|o| o.to_str().unwrap_or_default()) {
            Some(origin) if !origin_allowed(&app.config, origin, host) => {
                return Failure::forbidden("this request comes from another site").into_response();
            }
            None if session_cookie(req.headers()).is_some() => {
                return Failure::forbidden("a browser request without an Origin").into_response();
            }
            _ => {}
        }
    }
    if changes_state && req.headers().get(CSRF_HEADER).is_none_or(|v| v.as_bytes() != b"1") {
        return Failure::forbidden("a request that changes something needs the header X-RedShell: 1").into_response();
    }
    next.run(req).await
}

fn origin_allowed(config: &ServerConfig, origin: &str, host: Option<&str>) -> bool {
    let origin = origin.to_ascii_lowercase();
    let host = host.map(str::to_ascii_lowercase);
    let from_host = |scheme: &str| {
        host.as_deref().is_some_and(|h| crate::config::origin_of(&format!("{scheme}://{h}")).is_ok_and(|o| o == origin))
    };
    // Plain http is only ever this machine talking to itself.
    let local_http = || config.tls.is_none() && host.as_deref().is_some_and(is_loopback_host) && from_host("http");
    match config.public_origin.as_deref() {
        Some(public) if public.starts_with("https://") => origin == public,
        Some(public) => origin == public || local_http(),
        None => from_host("https") || local_http(),
    }
}

/// Whether a `Host` header (`name[:port]`, `[v6][:port]`) names this machine.
fn is_loopback_host(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    name == "localhost" || name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Lets signed-in requests through with their [`crate::auth::Principal`]
/// as an extension; a browser session used after an hour gets its cookie
/// again with a fresh lifetime.
pub async fn require_auth(State(app): State<Shared>, req: Request, next: Next) -> Response {
    let (mut parts, body) = req.into_parts();
    let client = client(&app.config, &parts);
    let cookie = session_cookie(&parts.headers);
    let Some(principal) = principal(&app, &parts.headers, &client) else {
        return Failure::unauthorized().into_response();
    };
    let renewed = principal.renewed;
    parts.extensions.insert(principal);
    let mut response = next.run(Request::from_parts(parts, body)).await;
    if renewed
        && let Some(token) = cookie
        && !response.headers().contains_key(header::SET_COOKIE)
    {
        response.headers_mut().append(header::SET_COOKIE, set_cookie(&token));
    }
    response
}

/// Who is signed in with the request's cookie or bearer token.
pub fn principal(app: &Shared, headers: &HeaderMap, client: &Client) -> Option<Principal> {
    app.auth.authenticate(session_cookie(headers).as_deref(), bearer(headers).as_deref(), client)
}

/// The session cookie's token, if the request has one.
pub fn session_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE)
        .map(|(_, value)| value.to_owned())
}

pub fn bearer(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| token.trim().to_owned())
}

/// `Set-Cookie` for a browser session.
pub fn set_cookie(token: &str) -> HeaderValue {
    cookie(token, SESSION_TTL.as_secs())
}

/// `Set-Cookie` that deletes the browser session cookie.
pub fn clear_cookie() -> HeaderValue {
    cookie("", 0)
}

fn cookie(value: &str, max_age: u64) -> HeaderValue {
    let cookie = format!("{COOKIE}={value}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age={max_age}");
    // Tokens are base64url, so the value is always a valid header.
    HeaderValue::from_str(&cookie).unwrap_or_else(|_| HeaderValue::from_static(""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use redshell_core::Settings;
    use std::path::Path;

    fn config(toml: &str) -> ServerConfig {
        ServerConfig::from_settings(Path::new("/x"), Settings::from_toml(toml).unwrap()).unwrap()
    }

    #[test]
    fn origins() {
        let plain = config("");
        assert!(origin_allowed(&plain, "http://127.0.0.1:4747", Some("127.0.0.1:4747")));
        assert!(origin_allowed(&plain, "http://[::1]:4747", Some("[::1]:4747")));
        assert!(origin_allowed(&plain, "http://localhost:4747", Some("localhost:4747")));
        assert!(origin_allowed(&plain, "https://box.ts.net", Some("box.ts.net")));
        assert!(!origin_allowed(&plain, "http://box.ts.net", Some("box.ts.net")), "plain http from the network");
        assert!(!origin_allowed(&plain, "https://evil.example", Some("box.ts.net")));
        assert!(!origin_allowed(&plain, "null", Some("box.ts.net")));
        assert!(!origin_allowed(&plain, "http://box.ts.net", None));

        let public = config("[server]\npublic_url = \"https://box.ts.net\"\n");
        assert!(origin_allowed(&public, "https://box.ts.net", Some("127.0.0.1:4747")));
        assert!(origin_allowed(&public, "https://box.ts.net", Some("box.ts.net")));
        for refused in ["http://box.ts.net", "https://other.ts.net", "http://127.0.0.1:4747"] {
            for host in ["box.ts.net", "other.ts.net", "127.0.0.1:4747"] {
                assert!(!origin_allowed(&public, refused, Some(host)), "{refused} via {host}");
            }
        }

        let dev = config("[server]\npublic_url = \"http://localhost:4747\"\n");
        assert!(origin_allowed(&dev, "http://localhost:4747", Some("box.lan")));
        assert!(origin_allowed(&dev, "http://127.0.0.1:4747", Some("127.0.0.1:4747")));
        assert!(!origin_allowed(&dev, "https://box.lan", Some("box.lan")), "only public_url once it is set");

        let tls = config("[server]\ntls_cert = \"c\"\ntls_key = \"k\"\n");
        assert!(!origin_allowed(&tls, "http://box:4747", Some("box:4747")), "no plain http next to TLS");
        assert!(!origin_allowed(&tls, "http://127.0.0.1:4747", Some("127.0.0.1:4747")));
    }

    #[test]
    fn forwarded_for_only_from_trusted_proxies() {
        let parts = |peer: &str, forwarded: &str| {
            let mut req = axum::http::Request::builder().header("x-forwarded-for", forwarded).body(()).unwrap();
            req.extensions_mut().insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
            req.into_parts().0
        };
        let trusting = config("[server]\ntrusted_proxies = [\"127.0.0.1\", \"10.0.0.2\"]\n");
        let ip = |peer: &str, forwarded: &str| client(&trusting, &parts(peer, forwarded)).ip;
        assert_eq!(ip("127.0.0.1:1", "6.6.6.6, 100.64.0.7"), "100.64.0.7");
        assert_eq!(ip("127.0.0.1:1", "6.6.6.6, 100.64.0.7, 10.0.0.2"), "100.64.0.7", "trusted hops skipped");
        assert_eq!(ip("127.0.0.1:1", "junk"), "127.0.0.1");
        assert_eq!(ip("127.0.0.1:1", "6.6.6.6, junk, 10.0.0.2"), "10.0.0.2", "stops at the last trusted hop");
        assert_eq!(ip("127.0.0.1:1", "6.6.6.6, junk"), "127.0.0.1");
        assert_eq!(ip("127.0.0.1:1", "100.64.0.7:51234"), "100.64.0.7");
        assert_eq!(ip("127.0.0.1:1", "[2001:db8::7]:443"), "2001:db8::7");
        assert_eq!(ip("127.0.0.1:1", "[2001:db8::7]"), "2001:db8::7");
        assert_eq!(ip("127.0.0.1:1", "2001:db8::7"), "2001:db8::7");
        assert_eq!(ip("127.0.0.1:1", "[2001:db8::7]x"), "127.0.0.1");
        assert_eq!(ip("127.0.0.1:1", ""), "127.0.0.1");
        assert_eq!(ip("6.6.6.6:1", "100.64.0.7"), "6.6.6.6", "an untrusted peer speaks for itself");
        assert_eq!(client(&config(""), &parts("127.0.0.1:1", "100.64.0.7")).ip, "127.0.0.1");
    }

    #[test]
    fn cookies_and_bearers() {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_static("a=b; __Host-redshell-session=tok; c=d"));
        headers.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer xyz"));
        assert_eq!(session_cookie(&headers).as_deref(), Some("tok"));
        assert_eq!(bearer(&headers).as_deref(), Some("xyz"));
        let cookie = set_cookie("tok");
        let cookie = cookie.to_str().unwrap();
        for flag in ["Secure", "HttpOnly", "SameSite=Strict", "Path=/", "Max-Age=2592000"] {
            assert!(cookie.contains(flag), "{cookie}");
        }
    }
}
