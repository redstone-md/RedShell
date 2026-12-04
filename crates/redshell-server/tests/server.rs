//! The server end to end: started on an ephemeral port with a temporary
//! config directory, driven over real HTTP and WebSocket connections.
//!
//! Sessions run `sh` and fake agent scripts, so those tests are Unix only;
//! Windows runs the auth and HTTP tests.

// The WebSocket helpers serve the Unix-only session tests.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use redshell_protocol::{ClientMessage, ServerMessage, SessionInfo, frame, unframe};
use redshell_server::connections::Limits;
use redshell_server::{RunningServer, ServerConfig};
use reqwest::StatusCode;
use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{self, Message, client::IntoClientRequest as _};

const PASSWORD: &str = "a long passphrase";

struct Harness {
    dir: tempfile::TempDir,
    server: RunningServer,
    http: reqwest::Client,
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

impl Harness {
    async fn start(extra: &str) -> Self {
        Self::start_with("listen = \"127.0.0.1:0\"", extra).await
    }

    /// A server whose `public_url` is `http://localhost:<port>`, which
    /// passkeys accept while developing. The port is picked before the
    /// server binds it, so another test may take it first: then it tries
    /// another.
    async fn on_localhost() -> Self {
        for _ in 0..10 {
            let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            let server = format!("listen = \"127.0.0.1:{port}\"\npublic_url = \"http://localhost:{port}\"");
            if let Ok(started) = Self::try_start(&server, "", |_| {}).await {
                return started;
            }
        }
        panic!("no free port for a localhost server");
    }

    async fn start_with(server: &str, extra: &str) -> Self {
        Self::start_tuned(server, extra, |_| {}).await
    }

    /// Like [`Self::start_with`], with the loaded configuration changed by `tune`.
    async fn start_tuned(server: &str, extra: &str, tune: impl FnOnce(&mut ServerConfig)) -> Self {
        Self::try_start(server, extra, tune).await.unwrap()
    }

    async fn try_start(server: &str, extra: &str, tune: impl FnOnce(&mut ServerConfig)) -> anyhow::Result<Self> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let dir = tempfile::tempdir().unwrap();
        let config = format!(
            "[server]\n{server}\napproval_timeout_secs = 5\n[ssh]\nimport_ssh_config = false\n\
             [terminal]\nshell = \"/bin/sh\"\nshell_integration = false\n{extra}"
        );
        std::fs::write(dir.path().join("config.toml"), config).unwrap();
        let mut config = ServerConfig::load(dir.path()).unwrap();
        tune(&mut config);
        let server = RunningServer::start(config).await?;
        Ok(Self { dir, server, http: client() })
    }

    fn origin(&self) -> String {
        format!("http://{}", self.server.addr)
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.origin())
    }

    fn post(&self, path: &str, body: Value) -> reqwest::RequestBuilder {
        self.http.post(self.url(path)).header("origin", self.origin()).json(&body)
    }

    /// Creates the account through the setup link; returns the cookie.
    async fn setup(&self) -> String {
        self.setup_from(&self.origin()).await
    }

    /// Like [`Self::setup`], from a page at `origin`.
    async fn setup_from(&self, origin: &str) -> String {
        let link = self.server.setup_link().unwrap().expect("no account yet");
        let code = link.split("code=").nth(1).unwrap();
        let body = json!({"code": code, "username": "me", "password": PASSWORD});
        let res = self.http.post(self.url("/api/setup")).header("origin", origin).json(&body).send().await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        cookie(res.headers()).expect("setup signs the browser in")
    }

    async fn device_token(&self) -> String {
        let body = json!({"username": "me", "password": PASSWORD, "device_name": "test"});
        let res: Value = self.post("/api/auth/sign-in", body).send().await.unwrap().json().await.unwrap();
        res["device_token"].as_str().unwrap().to_owned()
    }

    async fn create(&self, token: &str, body: Value) -> SessionInfo {
        let res = self.http.post(self.url("/api/sessions")).bearer_auth(token).json(&body).send().await.unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{}", res.text().await.unwrap());
        res.json().await.unwrap()
    }

    async fn ws(&self, token: &str) -> Ws {
        let mut req = format!("ws://{}/api/ws", self.server.addr).into_client_request().unwrap();
        req.headers_mut().insert("authorization", HeaderValue::from_str(&format!("Bearer {token}")).unwrap());
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        assert!(matches!(next(&mut ws).await, Event::Json(ServerMessage::Hello { .. })));
        ws
    }
}

/// An HTTP client that sends `X-RedShell: 1`, as every client of the API does.
fn client() -> reqwest::Client {
    let headers = HeaderMap::from_iter([(
        reqwest::header::HeaderName::from_static(redshell_protocol::CHANGE_HEADER),
        HeaderValue::from_static(redshell_protocol::CHANGE_HEADER_VALUE),
    )]);
    reqwest::Client::builder().default_headers(headers).build().unwrap()
}

/// The session cookie a response sets, checking its flags.
fn cookie(headers: &HeaderMap) -> Option<String> {
    let set = headers.get("set-cookie")?.to_str().unwrap();
    for flag in ["HttpOnly", "Secure", "SameSite=Strict", "Path=/"] {
        assert!(set.contains(flag), "{set}");
    }
    let value = set.strip_prefix("__Host-redshell-session=")?.split(';').next()?;
    Some(value.to_owned())
}

#[expect(clippy::large_enum_variant, reason = "short-lived test values")]
enum Event {
    Json(ServerMessage),
    /// Output bytes of an attached session.
    Output(Vec<u8>),
    Closed,
}

async fn next(ws: &mut Ws) -> Event {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(10), ws.next()).await.expect("no message in 10 s");
        return match message {
            Some(Ok(Message::Text(text))) => Event::Json(serde_json::from_str(&text).unwrap()),
            Some(Ok(Message::Binary(bytes))) => {
                let (_channel, data) = unframe(&bytes).unwrap();
                Event::Output(data.to_vec())
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => continue,
            Some(Ok(Message::Close(_)) | Err(_)) | None => Event::Closed,
        };
    }
}

async fn send(ws: &mut Ws, message: ClientMessage) {
    ws.send(Message::text(serde_json::to_string(&message).unwrap())).await.unwrap();
}

/// Reads until `wanted` returns something, collecting output on the way.
async fn until<T>(ws: &mut Ws, output: &mut Vec<u8>, mut wanted: impl FnMut(&Event, &[u8]) -> Option<T>) -> T {
    loop {
        let event = next(ws).await;
        if let Event::Output(data) = &event {
            output.extend_from_slice(data);
        }
        if let Some(found) = wanted(&event, output) {
            return found;
        }
        assert!(!matches!(event, Event::Closed), "the socket closed");
    }
}

/// Reads until the output collected so far shows `needle`.
async fn output_with(ws: &mut Ws, output: &mut Vec<u8>, needle: &str) {
    if !contains(output, needle) {
        until(ws, output, |_, out| contains(out, needle).then_some(())).await;
    }
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle.as_bytes())
}

#[tokio::test]
async fn setup_creates_the_first_account_once() {
    let h = Harness::start("").await;
    let info: Value = h.http.get(h.url("/api/auth/info")).send().await.unwrap().json().await.unwrap();
    assert_eq!(info["setup_required"], true);
    assert_eq!(info["min_password_length"], 10);
    assert!(h.server.setup_link().unwrap().unwrap().starts_with(&h.origin()));

    let wrong =
        h.post("/api/setup", json!({"code": "guess", "username": "me", "password": PASSWORD})).send().await.unwrap();
    assert_eq!(wrong.status(), StatusCode::FORBIDDEN);
    let cookie = h.setup().await;

    let me: Value = h
        .http
        .get(h.url("/api/auth/me"))
        .header("cookie", format!("__Host-redshell-session={cookie}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(me["username"], "me");
    let info: Value = h.http.get(h.url("/api/auth/info")).send().await.unwrap().json().await.unwrap();
    assert_eq!(info["setup_required"], false);
    assert!(h.server.setup_link().unwrap().is_none());
}

#[tokio::test]
async fn sign_in_fails_alike_and_backs_off() {
    let h = Harness::start("").await;
    h.setup().await;
    let attempt = |user: &str| h.post("/api/auth/sign-in", json!({"username": user, "password": "wrong password"}));
    let unknown = attempt("ghost").send().await.unwrap();
    let wrong = attempt("me").send().await.unwrap();
    assert_eq!((unknown.status(), wrong.status()), (StatusCode::UNAUTHORIZED, StatusCode::UNAUTHORIZED));
    assert_eq!(unknown.text().await.unwrap(), wrong.text().await.unwrap(), "no hint whether the user exists");
    assert_eq!(attempt("me").send().await.unwrap().status(), StatusCode::UNAUTHORIZED);
    let throttled = attempt("me").send().await.unwrap();
    assert_eq!(throttled.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(throttled.headers().contains_key("retry-after"));
    let body: Value = throttled.json().await.unwrap();
    assert_eq!(body["code"], "rate_limited");
    // Even the right password waits now.
    let right = h.post("/api/auth/sign-in", json!({"username": "me", "password": PASSWORD})).send().await.unwrap();
    assert_eq!(right.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn browser_requests_need_our_origin() {
    let h = Harness::start("").await;
    let cookie = format!("__Host-redshell-session={}", h.setup().await);
    let create = |origin: Option<&str>| {
        let mut req = h.http.post(h.url("/api/auth/sign-out")).header("cookie", &cookie).json(&json!({}));
        if let Some(origin) = origin {
            req = req.header("origin", origin);
        }
        req
    };
    assert_eq!(create(Some("https://evil.example")).send().await.unwrap().status(), StatusCode::FORBIDDEN);
    assert_eq!(create(None).send().await.unwrap().status(), StatusCode::FORBIDDEN);
    let mut req = format!("ws://{}/api/ws", h.server.addr).into_client_request().unwrap();
    req.headers_mut().insert("cookie", HeaderValue::from_str(&cookie).unwrap());
    req.headers_mut().insert("origin", HeaderValue::from_static("https://evil.example"));
    match tokio_tungstenite::connect_async(req).await {
        Err(tungstenite::Error::Http(res)) => assert_eq!(res.status(), 403),
        other => panic!("cross-site WebSocket accepted: {:?}", other.map(|_| ())),
    }
    let ok = create(Some(&h.origin())).send().await.unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    assert!(ok.headers().get("set-cookie").unwrap().to_str().unwrap().contains("Max-Age=0"), "sign-out clears it");
    let after = h.http.get(h.url("/api/auth/me")).header("cookie", &cookie).send().await.unwrap();
    assert_eq!(after.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn state_changes_need_the_redshell_header() {
    let h = Harness::start("").await;
    let cookie = format!("__Host-redshell-session={}", h.setup().await);
    let bare = reqwest::Client::new();
    // A body-less POST as a cross-site form or `fetch` without a preflight would send it.
    let res = bare
        .post(h.url("/api/auth/sign-out"))
        .header("cookie", &cookie)
        .header("origin", h.origin())
        .header("content-type", "text/plain")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert!(res.text().await.unwrap().contains("X-RedShell"));
    let token = h.device_token().await;
    let res = bare.delete(h.url("/api/sessions/nope")).bearer_auth(&token).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN, "bearer clients send it too");
    let wrong = bare.post(h.url("/api/auth/sign-out")).bearer_auth(&token).header("x-redshell", "0").send();
    assert_eq!(wrong.await.unwrap().status(), StatusCode::FORBIDDEN);
    let read = bare.get(h.url("/api/auth/me")).header("cookie", &cookie).send().await.unwrap();
    assert_eq!(read.status(), StatusCode::OK, "reading needs nothing");
    let ok = h.http.post(h.url("/api/auth/sign-out")).header("cookie", &cookie).header("origin", h.origin()).send();
    assert_eq!(ok.await.unwrap().status(), StatusCode::OK);
}

#[tokio::test]
async fn an_https_public_url_is_the_only_browser_origin_and_gets_hsts() {
    let h = Harness::start_with("listen = \"127.0.0.1:0\"\npublic_url = \"https://box.example.test\"", "").await;
    let cookie = format!("__Host-redshell-session={}", h.setup_from("https://box.example.test").await);
    let headers = h.http.get(h.url("/")).send().await.unwrap().headers().clone();
    assert_eq!(headers["strict-transport-security"], "max-age=31536000");
    let api = h.http.get(h.url("/api/auth/info")).send().await.unwrap();
    assert!(api.headers().contains_key("strict-transport-security"));

    let from = |origin: &str, path: &str| {
        h.http
            .post(h.url(path))
            .header("host", "box.example.test")
            .header("cookie", &cookie)
            .header("origin", origin)
            .send()
    };
    for origin in ["http://box.example.test", "http://127.0.0.1", &h.origin(), "https://evil.example"] {
        for path in ["/api/account/passkeys/begin", "/api/pair/KX7-4MP/approve", "/api/auth/sign-out"] {
            assert_eq!(from(origin, path).await.unwrap().status(), StatusCode::FORBIDDEN, "{origin} {path}");
        }
        let mut req = format!("ws://{}/api/ws", h.server.addr).into_client_request().unwrap();
        req.headers_mut().insert("cookie", HeaderValue::from_str(&cookie).unwrap());
        req.headers_mut().insert("host", HeaderValue::from_static("box.example.test"));
        req.headers_mut().insert("origin", HeaderValue::from_str(origin).unwrap());
        match tokio_tungstenite::connect_async(req).await {
            Err(tungstenite::Error::Http(res)) => assert_eq!(res.status(), 403),
            other => panic!("WebSocket from {origin} accepted: {:?}", other.map(|_| ())),
        }
    }
    assert_eq!(from("https://box.example.test", "/api/auth/sign-out").await.unwrap().status(), StatusCode::OK);
}

#[tokio::test]
async fn oversized_input_is_refused_before_it_is_recorded() {
    let h = Harness::start("").await;
    h.setup().await;
    let long_name = h.post("/api/auth/sign-in", json!({"username": "x".repeat(65), "password": "wrong password"}));
    let res = long_name.send().await.unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let huge = json!({"username": "me", "password": "p".repeat(17 << 10)});
    assert_eq!(h.post("/api/auth/sign-in", huge).send().await.unwrap().status(), StatusCode::PAYLOAD_TOO_LARGE);
    let pair = json!({"device_name": "d".repeat(17 << 10)});
    assert_eq!(h.post("/api/pair", pair).send().await.unwrap().status(), StatusCode::PAYLOAD_TOO_LARGE);

    let token = h.device_token().await;
    let host = json!({"name": "box", "host": "box.lan", "startup_command": "x".repeat(65 << 10)});
    let res = h.http.post(h.url("/api/hosts")).bearer_auth(&token).json(&host).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let host = json!({"name": "box", "host": "box.lan", "startup_command": "x".repeat(5000)});
    let res = h.http.post(h.url("/api/hosts")).bearer_auth(&token).json(&host).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let long = json!({"command": ["true"], "name": "n".repeat(101)});
    let res = h.http.post(h.url("/api/sessions")).bearer_auth(&token).json(&long).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST, "a session name has at most 100 characters");
}

#[tokio::test]
async fn a_trusted_proxy_names_the_client() {
    let h = Harness::start_with("listen = \"127.0.0.1:0\"\ntrusted_proxies = [\"127.0.0.1\"]", "").await;
    h.setup().await;
    let sign_in = |forwarded: &str| {
        let body = json!({"username": "me", "password": PASSWORD});
        h.post("/api/auth/sign-in", body).header("x-forwarded-for", forwarded).send()
    };
    let h = &h;
    let last_ip = |res: reqwest::Response| async move {
        let cookie = format!("__Host-redshell-session={}", cookie(res.headers()).unwrap());
        let sessions: Value = h
            .http
            .get(h.url("/api/account/sessions"))
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let current = sessions.as_array().unwrap().iter().find(|s| s["current"] == true).unwrap().clone();
        current["last_ip"].as_str().unwrap().to_owned()
    };
    assert_eq!(last_ip(sign_in("6.6.6.6, [2001:db8::7]:443").await.unwrap()).await, "2001:db8::7");
    assert_eq!(last_ip(sign_in("6.6.6.6, junk").await.unwrap()).await, "127.0.0.1", "nothing left of junk counts");
}

#[tokio::test]
async fn device_tokens_until_revoked() {
    let h = Harness::start("").await;
    h.setup().await;
    let token = h.device_token().await;
    assert_eq!(h.http.get(h.url("/api/sessions")).send().await.unwrap().status(), StatusCode::UNAUTHORIZED);
    let devices: Value =
        h.http.get(h.url("/api/account/devices")).bearer_auth(&token).send().await.unwrap().json().await.unwrap();
    assert_eq!((devices[0]["name"].as_str(), devices[0]["current"].as_bool()), (Some("test"), Some(true)));
    let id = devices[0]["id"].as_i64().unwrap();

    let mut ws = h.ws(&token).await;
    let other = h.device_token().await;
    let revoke = h.http.delete(h.url(&format!("/api/account/devices/{id}"))).bearer_auth(&other).send().await.unwrap();
    assert_eq!(revoke.status(), StatusCode::OK);
    assert!(matches!(next(&mut ws).await, Event::Closed), "a revoked device's socket closes");
    assert_eq!(
        h.http.get(h.url("/api/sessions")).bearer_auth(&token).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn a_socket_ends_with_its_sign_in_even_when_the_row_id_comes_back() {
    let h = Harness::start("").await;
    // The first browser session: row 1 of an empty table, which a new row would get again
    // if ids were reused.
    let first = format!("__Host-redshell-session={}", h.setup().await);
    let mut req = format!("ws://{}/api/ws", h.server.addr).into_client_request().unwrap();
    req.headers_mut().insert("cookie", HeaderValue::from_str(&first).unwrap());
    req.headers_mut().insert("origin", HeaderValue::from_str(&h.origin()).unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    assert!(matches!(next(&mut ws).await, Event::Json(ServerMessage::Hello { .. })));

    // The CLI signs everyone out behind the server's back; a new sign-in follows at once.
    let mut passwd = std::process::Command::new(env!("CARGO_BIN_EXE_redshell-server"))
        .args(["--config", h.dir.path().to_str().unwrap(), "user", "passwd", "me", "--password-stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    use std::io::Write as _;
    writeln!(passwd.stdin.take().unwrap(), "{PASSWORD}").unwrap();
    assert!(passwd.wait().unwrap().success());
    let res = h.post("/api/auth/sign-in", json!({"username": "me", "password": PASSWORD})).send().await.unwrap();
    let second = format!("__Host-redshell-session={}", cookie(res.headers()).unwrap());
    assert_eq!(h.http.get(h.url("/api/auth/me")).header("cookie", &first).send().await.unwrap().status(), 401);
    assert_eq!(h.http.get(h.url("/api/auth/me")).header("cookie", &second).send().await.unwrap().status(), 200);

    // The socket notices at its next ping (every 30 s).
    let closed = tokio::time::timeout(Duration::from_secs(40), async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => {}
            }
        }
    });
    closed.await.expect("the old socket stayed open");
}

#[tokio::test]
async fn static_pages_carry_security_headers() {
    let h = Harness::start("").await;
    for path in ["/", "/s/abc", "/signin", "/pair", "/settings/passkeys", "/hosts/box.lan"] {
        let res = h.http.get(h.url(path)).header("accept", "text/html,*/*").send().await.unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        let headers = res.headers();
        assert_eq!(headers["x-frame-options"], "DENY");
        assert_eq!(headers["referrer-policy"], "no-referrer");
        assert_eq!(headers["x-content-type-options"], "nosniff");
        assert_eq!(headers["cache-control"], "no-cache");
        assert!(headers["content-security-policy"].to_str().unwrap().contains("script-src 'self';"));
        assert!(headers["content-type"].to_str().unwrap().starts_with("text/html"));
    }
    assert_eq!(h.http.get(h.url("/missing.js")).send().await.unwrap().status(), StatusCode::NOT_FOUND);
    let api = h.http.get(h.url("/api/nope")).send().await.unwrap();
    assert_eq!(api.status(), StatusCode::NOT_FOUND);
    assert_eq!(api.json::<Value>().await.unwrap()["code"], "not_found");
}

#[tokio::test]
async fn slow_idle_and_surplus_connections_are_closed() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpStream;

    let limits = Limits { max_connections: 3, request_timeout: Duration::from_secs(1), ..Limits::default() };
    let h = Harness::start_tuned("listen = \"127.0.0.1:0\"", "", |c| c.limits = limits).await;
    let addr = h.server.addr;
    /// How long until the server closes `stream`, reading whatever it sends.
    async fn closed_after(stream: &mut TcpStream) -> Duration {
        let start = std::time::Instant::now();
        let mut buf = [0u8; 4096];
        loop {
            match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await {
                Ok(Ok(0) | Err(_)) => return start.elapsed(),
                Ok(Ok(_)) => {}
                Err(_) => panic!("still open after 5 s"),
            }
        }
    }

    // Headers that never end (slowloris).
    let mut slow = TcpStream::connect(addr).await.unwrap();
    slow.write_all(b"GET /api/auth/info HTTP/1.1\r\nHost: x\r\nX-Slow: ").await.unwrap();
    assert!(closed_after(&mut slow).await < Duration::from_secs(3));
    // A kept-alive connection that goes quiet after its request.
    let mut idle = TcpStream::connect(addr).await.unwrap();
    idle.write_all(b"GET /api/auth/info HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
    assert!(closed_after(&mut idle).await < Duration::from_secs(3));

    // Three silent connections take every place: a fourth is closed at once.
    let mut silent = Vec::new();
    for _ in 0..3 {
        silent.push(TcpStream::connect(addr).await.unwrap());
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut surplus = TcpStream::connect(addr).await.unwrap();
    assert!(closed_after(&mut surplus).await < Duration::from_millis(500));
    for mut stream in silent {
        closed_after(&mut stream).await;
    }
    let info = h.http.get(h.url("/api/auth/info")).send().await.unwrap();
    assert_eq!(info.status(), StatusCode::OK, "their places are free again");
}

/// A browser with a software passkey, standing in for the user's phone.
struct Browser<'a> {
    h: &'a Harness,
    cookie: String,
    key: webauthn_authenticator_rs::softpasskey::SoftPasskey,
    origin: reqwest::Url,
}

impl Browser<'_> {
    fn post(&self, path: &str, body: Value) -> reqwest::RequestBuilder {
        self.h.post(path, body).header("cookie", &self.cookie)
    }

    /// Registers a passkey; returns its credential id and the user handle.
    async fn register(&mut self, name: &str) -> (String, String) {
        use webauthn_authenticator_rs::WebauthnAuthenticator as _;
        let begin: Value =
            self.post("/api/account/passkeys/begin", json!({})).send().await.unwrap().json().await.unwrap();
        let mut options = begin["options"].clone();
        let selection = &mut options["publicKey"]["authenticatorSelection"];
        assert_eq!(selection["residentKey"], "required", "a discoverable passkey");
        // The software key stores no credentials of its own; the test keeps the user handle instead.
        selection["requireResidentKey"] = json!(false);
        selection["residentKey"] = json!("discouraged");
        let handle = options["publicKey"]["user"]["id"].as_str().unwrap().to_owned();
        let credential =
            self.key.do_registration(self.origin.clone(), serde_json::from_value(options).unwrap()).unwrap();
        let credential = serde_json::to_value(credential).unwrap();
        let finish = json!({"ceremony": begin["ceremony"], "credential": credential, "name": name});
        let res = self.post("/api/account/passkeys/finish", finish).send().await.unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{}", res.text().await.unwrap());
        (credential["id"].as_str().unwrap().to_owned(), handle)
    }

    /// Answers a sign-in challenge as a browser would with a discoverable passkey.
    fn sign_in_answer(&mut self, begin: &Value, credential_id: &str, handle: &str) -> Value {
        use webauthn_authenticator_rs::WebauthnAuthenticator as _;
        let mut options = begin["options"].clone();
        assert!(options["publicKey"]["allowCredentials"].as_array().is_none_or(Vec::is_empty), "no name needed");
        options["publicKey"]["allowCredentials"] = json!([{"type": "public-key", "id": credential_id}]);
        let answer = self.key.do_authentication(self.origin.clone(), serde_json::from_value(options).unwrap()).unwrap();
        let mut answer = serde_json::to_value(answer).unwrap();
        answer["response"]["userHandle"] = json!(handle);
        answer
    }
}

#[tokio::test]
async fn passkeys_register_sign_in_and_can_replace_the_password() {
    let h = Harness::on_localhost().await;
    let info: Value = h.http.get(h.url("/api/auth/info")).send().await.unwrap().json().await.unwrap();
    assert_eq!(info["passkeys"], true);
    let session = format!("__Host-redshell-session={}", h.setup().await);
    let origin = format!("http://localhost:{}", h.server.addr.port()).parse().unwrap();
    let mut browser =
        Browser { h: &h, cookie: session, key: webauthn_authenticator_rs::softpasskey::SoftPasskey::new(true), origin };
    let (credential_id, handle) = browser.register("Test key").await;
    let list: Value = h
        .http
        .get(h.url("/api/account/passkeys"))
        .header("cookie", &browser.cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!((list[0]["name"].as_str(), list[0]["last_used_at"].is_null()), (Some("Test key"), true));

    // Usernameless sign-in, for a desktop.
    let begin: Value = h.post("/api/auth/passkey/begin", json!({})).send().await.unwrap().json().await.unwrap();
    let answer = browser.sign_in_answer(&begin, &credential_id, &handle);
    let finish = json!({"ceremony": begin["ceremony"], "credential": answer, "device_name": "Desk"});
    let signed: Value = h.post("/api/auth/passkey/finish", finish.clone()).send().await.unwrap().json().await.unwrap();
    assert_eq!(signed["user"]["username"], "me");
    let token = signed["device_token"].as_str().unwrap();
    let account: Value =
        h.http.get(h.url("/api/account")).bearer_auth(token).send().await.unwrap().json().await.unwrap();
    assert_eq!((account["passkeys"].as_u64(), account["passkey_only"].as_bool()), (Some(1), Some(false)));
    let replay = h.post("/api/auth/passkey/finish", finish).send().await.unwrap();
    assert_eq!(replay.status(), StatusCode::UNAUTHORIZED, "a ceremony is used once");

    // A browser gets a cookie, also after strangers started more sign-ins than the server ever held.
    let begin: Value = h.post("/api/auth/passkey/begin", json!({})).send().await.unwrap().json().await.unwrap();
    for _ in 0..600 {
        assert_eq!(h.post("/api/auth/passkey/begin", json!({})).send().await.unwrap().status(), StatusCode::OK);
    }
    let answer = browser.sign_in_answer(&begin, &credential_id, &handle);
    let res = h
        .post("/api/auth/passkey/finish", json!({"ceremony": begin["ceremony"], "credential": answer}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(cookie(res.headers()).is_some());
    let list: Value =
        h.http.get(h.url("/api/account/passkeys")).bearer_auth(token).send().await.unwrap().json().await.unwrap();
    assert!(list[0]["last_used_at"].is_i64());
    let id = list[0]["id"].as_i64().unwrap();

    // Passkey-only: the right password is refused with a reason, the last passkey stays.
    let only = |enabled: bool| {
        h.http.put(h.url("/api/account/passkey-only")).bearer_auth(token).json(&json!({"enabled": enabled})).send()
    };
    let account: Value = only(true).await.unwrap().json().await.unwrap();
    assert_eq!(account["passkey_only"], true);
    let password = h.post("/api/auth/sign-in", json!({"username": "me", "password": PASSWORD})).send().await.unwrap();
    assert_eq!(password.status(), StatusCode::FORBIDDEN);
    assert_eq!(password.json::<Value>().await.unwrap()["code"], "passkey_required");
    let wrong =
        h.post("/api/auth/sign-in", json!({"username": "me", "password": "not the password"})).send().await.unwrap();
    assert_eq!(wrong.json::<Value>().await.unwrap()["code"], "invalid_credentials", "strangers learn nothing");
    let revoke = || h.http.delete(h.url(&format!("/api/account/passkeys/{id}"))).bearer_auth(token).send();
    assert_eq!(revoke().await.unwrap().status(), StatusCode::CONFLICT);
    let renamed = h
        .http
        .patch(h.url(&format!("/api/account/passkeys/{id}")))
        .bearer_auth(token)
        .json(&json!({"name": "Phone"}))
        .send()
        .await
        .unwrap();
    assert_eq!(renamed.json::<Value>().await.unwrap()["name"], "Phone");

    // The CLI gives a user who lost their passkeys their password back.
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_redshell-server"))
        .args(["--config", h.dir.path().to_str().unwrap(), "user", "reset-passkeys", "me"])
        .output()
        .unwrap();
    assert!(status.status.success(), "{status:?}");
    let password = h.post("/api/auth/sign-in", json!({"username": "me", "password": PASSWORD})).send().await.unwrap();
    assert_eq!(password.status(), StatusCode::OK);
    assert_eq!(revoke().await.unwrap().status(), StatusCode::NOT_FOUND, "already gone");
    assert_eq!(only(true).await.unwrap().status(), StatusCode::CONFLICT, "needs a passkey");
}

/// Makes every sign-in's last re-authentication too old to count.
fn expire_reauth(h: &Harness) {
    let db = rusqlite::Connection::open(h.dir.path().join("server.sqlite3")).unwrap();
    db.execute_batch("UPDATE browser_sessions SET reauth_at = 0; UPDATE devices SET reauth_at = 0;").unwrap();
}

#[tokio::test]
async fn account_takeover_steps_need_a_recent_reauthentication() {
    let h = Harness::on_localhost().await;
    let session = format!("__Host-redshell-session={}", h.setup().await);
    let origin = format!("http://localhost:{}", h.server.addr.port()).parse().unwrap();
    let mut browser =
        Browser { h: &h, cookie: session, key: webauthn_authenticator_rs::softpasskey::SoftPasskey::new(true), origin };
    browser.register("Test key").await;
    let call = |method: reqwest::Method, path: &str, body: Value| {
        h.http
            .request(method, h.url(path))
            .header("cookie", &browser.cookie)
            .header("origin", h.origin())
            .json(&body)
            .send()
    };
    let account = || async {
        let res = call(reqwest::Method::GET, "/api/account", json!(null)).await.unwrap();
        res.json::<Value>().await.unwrap()
    };
    let refused = |res: reqwest::Response| async move {
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
        assert_eq!(res.json::<Value>().await.unwrap()["code"], "reauth_required");
    };
    assert!(account().await["reauth_expires_at"].is_i64(), "signing in counts");

    expire_reauth(&h);
    assert!(account().await.get("reauth_expires_at").is_none());
    let device = h.device_token().await;
    let devices: Value =
        h.http.get(h.url("/api/account/devices")).bearer_auth(&device).send().await.unwrap().json().await.unwrap();
    let device_id = devices[0]["id"].as_i64().unwrap();
    let passkeys: Value =
        call(reqwest::Method::GET, "/api/account/passkeys", json!(null)).await.unwrap().json().await.unwrap();
    let passkey_id = passkeys[0]["id"].as_i64().unwrap();
    let started: Value =
        h.post("/api/pair", json!({"device_name": "Desk"})).send().await.unwrap().json().await.unwrap();
    let code = started["code"].as_str().unwrap();

    refused(call(reqwest::Method::POST, "/api/account/passkeys/begin", json!({})).await.unwrap()).await;
    refused(call(reqwest::Method::PUT, "/api/account/passkey-only", json!({"enabled": true})).await.unwrap()).await;
    refused(call(reqwest::Method::DELETE, &format!("/api/account/passkeys/{passkey_id}"), json!(null)).await.unwrap())
        .await;
    refused(call(reqwest::Method::DELETE, &format!("/api/account/devices/{device_id}"), json!(null)).await.unwrap())
        .await;
    refused(call(reqwest::Method::POST, &format!("/api/pair/{code}/approve"), json!({})).await.unwrap()).await;
    let shown = call(reqwest::Method::GET, &format!("/api/pair/{code}"), json!(null)).await.unwrap();
    assert_eq!(shown.status(), StatusCode::OK, "looking needs nothing more");

    // The password again.
    let wrong = call(reqwest::Method::POST, "/api/auth/reauth", json!({"method": "password", "password": "nope"}));
    assert_eq!(wrong.await.unwrap().json::<Value>().await.unwrap()["code"], "invalid_credentials");
    let right = call(reqwest::Method::POST, "/api/auth/reauth", json!({"method": "password", "password": PASSWORD}));
    let right: Value = right.await.unwrap().json().await.unwrap();
    assert!(right["reauth_expires_at"].as_i64().unwrap() > 0);
    let revoked = call(reqwest::Method::DELETE, &format!("/api/account/devices/{device_id}"), json!(null));
    assert_eq!(revoked.await.unwrap().status(), StatusCode::OK);

    // Or a passkey.
    expire_reauth(&h);
    let begin: Value =
        call(reqwest::Method::POST, "/api/auth/reauth/passkey/begin", json!({})).await.unwrap().json().await.unwrap();
    let answer = {
        use webauthn_authenticator_rs::WebauthnAuthenticator as _;
        let options = serde_json::from_value(begin["options"].clone()).unwrap();
        serde_json::to_value(browser.key.do_authentication(browser.origin.clone(), options).unwrap()).unwrap()
    };
    let reauth = json!({"method": "passkey", "ceremony": begin["ceremony"], "credential": answer});
    let res = call(reqwest::Method::POST, "/api/auth/reauth", reauth.clone()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK, "{}", res.text().await.unwrap());
    let replay = call(reqwest::Method::POST, "/api/auth/reauth", reauth).await.unwrap();
    assert_eq!(replay.status(), StatusCode::UNAUTHORIZED, "a ceremony is used once");
    let approved = call(reqwest::Method::POST, &format!("/api/pair/{code}/approve"), json!({})).await.unwrap();
    assert_eq!(approved.status(), StatusCode::OK);

    // A paired device has proved nothing itself.
    let url = h.url(&format!("/api/pair/{}", started["id"].as_str().unwrap()));
    let collected: Value = h
        .http
        .get(url)
        .bearer_auth(started["poll_secret"].as_str().unwrap())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let paired = collected["device_token"].as_str().unwrap();
    let res = h.http.post(h.url("/api/account/passkeys/begin")).bearer_auth(paired).json(&json!({})).send().await;
    refused(res.unwrap()).await;

    // Passkey-only: the password no longer re-authenticates.
    let only = call(reqwest::Method::PUT, "/api/account/passkey-only", json!({"enabled": true})).await.unwrap();
    assert_eq!(only.status(), StatusCode::OK);
    let me = h.http.get(h.url("/api/auth/me")).bearer_auth(paired).send().await.unwrap();
    assert_eq!(me.status(), StatusCode::UNAUTHORIZED, "paired from a password sign-in, so it ended");
    let password = call(reqwest::Method::POST, "/api/auth/reauth", json!({"method": "password", "password": PASSWORD}));
    assert_eq!(password.await.unwrap().json::<Value>().await.unwrap()["code"], "passkey_required");
}

#[tokio::test]
async fn passkeys_need_a_secure_public_url() {
    let h = Harness::start("").await;
    let info: Value = h.http.get(h.url("/api/auth/info")).send().await.unwrap().json().await.unwrap();
    assert_eq!(info["passkeys"], false);
    let res = h.post("/api/auth/passkey/begin", json!({})).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["code"], "unavailable");
    assert!(body["message"].as_str().unwrap().contains("public_url"));
}

#[tokio::test]
async fn desktops_pair_with_a_code_typed_in_a_signed_in_browser() {
    let h = Harness::start("").await;
    let cookie = format!("__Host-redshell-session={}", h.setup().await);
    let pair = |name: &str| h.post("/api/pair", json!({"device_name": name, "platform": "Linux"})).send();
    let started: Value = pair("Work laptop").await.unwrap().json().await.unwrap();
    let (id, code, secret) = (&started["id"], started["code"].as_str().unwrap(), &started["poll_secret"]);
    assert_eq!(started["url"], format!("{}/pair", h.origin()));
    let poll =
        |secret: &str| h.http.get(h.url(&format!("/api/pair/{}", id.as_str().unwrap()))).bearer_auth(secret).send();
    let status: Value = poll(secret.as_str().unwrap()).await.unwrap().json().await.unwrap();
    assert_eq!(status["state"], "pending", "polled before approval");
    assert_eq!(poll("wrong secret").await.unwrap().status(), StatusCode::NOT_FOUND);

    // The browser: the code needs a sign-in, comes only in the path, and a wrong one is not found.
    let browser = |method: reqwest::Method, path: &str| {
        h.http.request(method, h.url(path)).header("cookie", &cookie).header("origin", h.origin())
    };
    let anonymous = h.http.get(h.url(&format!("/api/pair/{code}"))).send().await.unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    let wrong = browser(reqwest::Method::GET, "/api/pair/ZZZ-ZZZ").send().await.unwrap();
    assert_eq!(wrong.status(), StatusCode::NOT_FOUND);
    let info: Value = browser(reqwest::Method::GET, &format!("/api/pair/{}", code.to_lowercase()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!((info["device_name"].as_str(), info["platform"].as_str()), (Some("Work laptop"), Some("Linux")));
    assert_eq!(info["same_address"], true, "both on this machine");
    let from_link =
        browser(reqwest::Method::POST, &format!("/api/pair/{code}/approve?code={code}")).send().await.unwrap();
    assert_eq!(from_link.status(), StatusCode::BAD_REQUEST, "a code in a link is not accepted");
    let cross_site = h.http.post(h.url(&format!("/api/pair/{code}/approve"))).header("cookie", &cookie);
    let cross_site = cross_site.header("origin", "https://evil.example").send().await.unwrap();
    assert_eq!(cross_site.status(), StatusCode::FORBIDDEN);
    let approved = browser(reqwest::Method::POST, &format!("/api/pair/{code}/approve")).send().await.unwrap();
    assert_eq!(approved.status(), StatusCode::OK);
    let again = browser(reqwest::Method::POST, &format!("/api/pair/{code}/reject")).send().await.unwrap();
    assert_eq!(again.status(), StatusCode::CONFLICT);

    // The device collects its token once.
    let status: Value = poll(secret.as_str().unwrap()).await.unwrap().json().await.unwrap();
    assert_eq!((status["state"].as_str(), status["user"]["username"].as_str()), (Some("approved"), Some("me")));
    let token = status["device_token"].as_str().unwrap();
    let devices: Value =
        h.http.get(h.url("/api/account/devices")).bearer_auth(token).send().await.unwrap().json().await.unwrap();
    assert_eq!(devices[0]["name"], "Work laptop");
    assert_eq!(poll(secret.as_str().unwrap()).await.unwrap().status(), StatusCode::NOT_FOUND, "only once");

    // A rejected request tells the device so.
    let started: Value = pair("Stranger").await.unwrap().json().await.unwrap();
    let code = started["code"].as_str().unwrap();
    browser(reqwest::Method::POST, &format!("/api/pair/{code}/reject")).send().await.unwrap();
    let url = h.url(&format!("/api/pair/{}", started["id"].as_str().unwrap()));
    let status: Value = h
        .http
        .get(url)
        .bearer_auth(started["poll_secret"].as_str().unwrap())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["state"], "rejected");

    // An approval lasts only as long as the sign-in that gave it.
    let started: Value = pair("Late").await.unwrap().json().await.unwrap();
    let code = started["code"].as_str().unwrap();
    let approved = browser(reqwest::Method::POST, &format!("/api/pair/{code}/approve")).send().await.unwrap();
    assert_eq!(approved.status(), StatusCode::OK);
    browser(reqwest::Method::POST, "/api/auth/sign-out").send().await.unwrap();
    let url = h.url(&format!("/api/pair/{}", started["id"].as_str().unwrap()));
    let status: Value = h
        .http
        .get(url)
        .bearer_auth(started["poll_secret"].as_str().unwrap())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["state"], "rejected", "the approving browser signed out before the device collected");
}

#[tokio::test]
async fn browsers_subscribe_to_push_and_choose_events() {
    let h = Harness::start("").await;
    let cookie = format!("__Host-redshell-session={}", h.setup().await);
    let key: Value =
        h.http.get(h.url("/api/push/key")).header("cookie", &cookie).send().await.unwrap().json().await.unwrap();
    assert_eq!(key["vapid_public_key"].as_str().unwrap().len(), 87, "an uncompressed P-256 point");
    let call = |method: reqwest::Method, path: &str, body: Value| {
        h.http.request(method, h.url(path)).header("cookie", &cookie).header("origin", h.origin()).json(&body).send()
    };
    // A browser's subscription, never posted to here: .invalid names resolve nowhere.
    let endpoint = "https://push.example.invalid/send/abc";
    let p256dh = "BLn9b-VR0ca83knDNZ32dCHGyjJp-1riX9ZTN40MqV8K_LpQmLqxC_DoHvqvFXO_nGdAB4W9dogZb_sM-uV4JbY";
    let subscription = |endpoint: &str| json!({"endpoint": endpoint, "expirationTime": null, "keys": {"p256dh": p256dh, "auth": "_ordMnz7uTCmrpBTeUV4Bw"}});
    let res = call(reqwest::Method::POST, "/api/push/subscriptions", subscription(endpoint)).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK, "{}", res.text().await.unwrap());
    let private =
        call(reqwest::Method::POST, "/api/push/subscriptions", subscription("https://10.0.0.1/x")).await.unwrap();
    assert_eq!(private.status(), StatusCode::BAD_REQUEST);
    let plain = call(reqwest::Method::POST, "/api/push/subscriptions", subscription("http://push.example.com/x"))
        .await
        .unwrap();
    assert_eq!(plain.status(), StatusCode::BAD_REQUEST);
    let token = h.device_token().await;
    let device = h
        .http
        .post(h.url("/api/push/subscriptions"))
        .bearer_auth(&token)
        .json(&subscription(endpoint))
        .send()
        .await
        .unwrap();
    assert_eq!(device.status(), StatusCode::BAD_REQUEST, "for browsers only");

    let list: Value =
        call(reqwest::Method::GET, "/api/push/subscriptions", json!(null)).await.unwrap().json().await.unwrap();
    assert_eq!((list[0]["endpoint"].as_str(), list[0]["current"].as_bool()), (Some(endpoint), Some(true)));
    assert_eq!(list[0]["events"].as_array().unwrap().len(), 5, "everything by default");
    let events = json!({"endpoint": endpoint, "events": ["approval_requested", "failed"]});
    assert_eq!(call(reqwest::Method::PUT, "/api/push/subscriptions", events).await.unwrap().status(), StatusCode::OK);
    let list: Value =
        call(reqwest::Method::GET, "/api/push/subscriptions", json!(null)).await.unwrap().json().await.unwrap();
    assert_eq!(list[0]["events"], json!(["approval_requested", "failed"]));

    let gone = json!({"endpoint": endpoint});
    assert_eq!(
        call(reqwest::Method::DELETE, "/api/push/subscriptions", gone.clone()).await.unwrap().status(),
        StatusCode::OK
    );
    assert_eq!(
        call(reqwest::Method::DELETE, "/api/push/subscriptions", gone).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn hosts_are_saved_in_the_config_and_offered_at_once() {
    let h = Harness::start("").await;
    h.setup().await;
    let token = h.device_token().await;
    let hosts = || h.http.get(h.url("/api/hosts")).bearer_auth(&token).send();
    let send = |method: reqwest::Method, path: &str, body: Value| {
        h.http.request(method, h.url(path)).bearer_auth(&token).json(&body).send()
    };
    let profiles = || async {
        let list: Vec<Value> =
            h.http.get(h.url("/api/profiles")).bearer_auth(&token).send().await.unwrap().json().await.unwrap();
        list.into_iter().filter_map(|p| p["id"].as_str().map(str::to_owned)).collect::<Vec<_>>()
    };

    let host = json!({"name": "box", "host": "box.lan", "port": 2222, "group": "lab", "origin": "redshell"});
    let created = send(reqwest::Method::POST, "/api/hosts", host.clone()).await.unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    assert!(profiles().await.contains(&"ssh:box".to_owned()), "offered without a restart");
    let listed: Value = hosts().await.unwrap().json().await.unwrap();
    assert_eq!((listed[0]["name"].as_str(), listed[0]["origin"].as_str()), (Some("box"), Some("redshell")));
    let config = std::fs::read_to_string(h.dir.path().join("config.toml")).unwrap();
    assert!(config.starts_with("[server]\n") && config.contains("[[ssh.hosts]]\nname = \"box\""), "{config}");

    let taken = send(reqwest::Method::POST, "/api/hosts", host).await.unwrap();
    assert_eq!(taken.status(), StatusCode::CONFLICT);
    let dash = send(reqwest::Method::POST, "/api/hosts", json!({"name": "x", "host": "-oProxyCommand=sh"})).await;
    assert_eq!(dash.unwrap().status(), StatusCode::BAD_REQUEST);
    let secret = json!({"name": "pw", "host": "pw.lan", "password": "hunter2"});
    assert!(send(reqwest::Method::POST, "/api/hosts", secret).await.unwrap().status().is_client_error());

    let renamed = send(reqwest::Method::PUT, "/api/hosts/box", json!({"name": "pi", "host": "pi.lan"})).await.unwrap();
    assert_eq!(renamed.status(), StatusCode::OK);
    assert!(profiles().await.contains(&"ssh:pi".to_owned()));
    assert!(!profiles().await.contains(&"ssh:box".to_owned()));
    let gone = h.http.delete(h.url("/api/hosts/pi")).bearer_auth(&token).send().await.unwrap();
    assert_eq!(gone.status(), StatusCode::OK);
    let missing = h.http.delete(h.url("/api/hosts/pi")).bearer_auth(&token).send().await.unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(hosts().await.unwrap().json::<Value>().await.unwrap(), json!([]));
}

#[tokio::test]
async fn folders_list_subfolders_only() {
    let h = Harness::start("").await;
    h.setup().await;
    let token = h.device_token().await;
    let root = tempfile::tempdir().unwrap();
    for folder in ["b", "A"] {
        std::fs::create_dir(root.path().join(folder)).unwrap();
    }
    std::fs::write(root.path().join("file.txt"), "x").unwrap();
    let list = |path: String| h.http.get(h.url("/api/fs/folders")).query(&[("path", path)]).bearer_auth(&token).send();
    let listing: Value = list(root.path().display().to_string()).await.unwrap().json().await.unwrap();
    assert_eq!(listing["folders"], json!(["A", "b"]));
    assert_eq!(listing["truncated"], false);
    assert_eq!(list("relative".into()).await.unwrap().status(), StatusCode::BAD_REQUEST);
    let missing = root.path().join("missing").display().to_string();
    assert_eq!(list(missing).await.unwrap().status(), StatusCode::BAD_REQUEST);
}

#[cfg(unix)]
#[tokio::test]
async fn sessions_stream_to_late_joiners_and_follow_the_typist() {
    let h = Harness::start("").await;
    h.setup().await;
    let token = h.device_token().await;
    let script = "printf hi; read line; echo \"got:$line\"; sleep 5";
    let session = h.create(&token, json!({"command": ["sh", "-c", script], "cols": 80, "rows": 24})).await;
    assert_eq!(session.kind, redshell_protocol::SessionKind::Command);

    let mut first = h.ws(&token).await;
    send(&mut first, ClientMessage::Attach { session: session.id.clone(), cols: 80, rows: 24 }).await;
    let mut out1 = Vec::new();
    let (channel, data) = until(&mut first, &mut out1, |e, _| match e {
        Event::Json(ServerMessage::Attached { channel, snapshot, .. }) => Some((*channel, snapshot.data.clone())),
        _ => None,
    })
    .await;
    out1.extend_from_slice(data.as_bytes());
    output_with(&mut first, &mut out1, "hi").await;

    // A late joiner gets the screen as a snapshot.
    let mut second = h.ws(&token).await;
    send(&mut second, ClientMessage::Attach { session: session.id.clone(), cols: 100, rows: 30 }).await;
    let mut out2 = Vec::new();
    let (channel2, snapshot) = until(&mut second, &mut out2, |e, _| match e {
        Event::Json(ServerMessage::Attached { channel, snapshot, session }) => {
            Some((*channel, (snapshot.clone(), session.cols)))
        }
        _ => None,
    })
    .await;
    assert!(snapshot.0.data.contains("hi"), "{:?}", snapshot.0.data);
    assert_eq!((snapshot.0.cols, snapshot.1), (80, 80), "the first client still sizes it");

    // Typing from the second client sizes the session to it; both see the output.
    second.send(Message::binary(frame(channel2, b"abc\r"))).await.unwrap();
    until(&mut first, &mut out1, |e, _| {
        matches!(e, Event::Json(ServerMessage::Resized { cols: 100, rows: 30, .. })).then_some(())
    })
    .await;
    output_with(&mut first, &mut out1, "got:abc").await;
    output_with(&mut second, &mut out2, "got:abc").await;
    let list: Vec<SessionInfo> =
        h.http.get(h.url("/api/sessions")).bearer_auth(&token).send().await.unwrap().json().await.unwrap();
    assert_eq!((list[0].cols, list[0].rows), (100, 30));

    // The first client resizes; it does not own the size, so nothing changes.
    send(&mut first, ClientMessage::Resize { channel, cols: 60, rows: 20 }).await;
    send(&mut first, ClientMessage::Input { channel, data: String::new() }).await;
    until(&mut second, &mut out2, |e, _| {
        matches!(e, Event::Json(ServerMessage::Resized { cols: 60, rows: 20, .. })).then_some(())
    })
    .await;

    let killed =
        h.http.delete(h.url(&format!("/api/sessions/{}", session.id))).bearer_auth(&token).send().await.unwrap();
    assert_eq!(killed.status(), StatusCode::OK);
    until(&mut first, &mut out1, |e, _| matches!(e, Event::Json(ServerMessage::Detached { .. })).then_some(())).await;
    let list: Vec<SessionInfo> =
        h.http.get(h.url("/api/sessions")).bearer_auth(&token).send().await.unwrap().json().await.unwrap();
    assert!(list.is_empty());
}

/// Reads until `needle` shows in the output or in a snapshot; returns
/// whether a snapshot (a resync) came on the way.
async fn seen_with_resync(ws: &mut Ws, needle: &str) -> bool {
    let mut out = Vec::new();
    let mut resynced = false;
    until(ws, &mut out, |e, out| {
        if let Event::Json(ServerMessage::Snapshot { snapshot, .. }) = e {
            resynced = true;
            if snapshot.data.contains(needle) {
                return Some(());
            }
        }
        contains(&out[out.len().saturating_sub(64 * 1024)..], needle).then_some(())
    })
    .await;
    resynced
}

#[cfg(unix)]
#[tokio::test]
async fn a_slow_client_blocks_nobody_and_resyncs() {
    let h = Harness::start("").await;
    h.setup().await;
    let token = h.device_token().await;
    let flood = "read go; head -c 40000000 /dev/zero | tr '\\0' x; echo; echo END-MARK; sleep 10";
    let session = h.create(&token, json!({"command": ["sh", "-c", flood]})).await;
    let attach = ClientMessage::Attach { session: session.id.clone(), cols: 80, rows: 24 };
    let mut slow = h.ws(&token).await;
    send(&mut slow, attach.clone()).await;
    let mut fast = h.ws(&token).await;
    send(&mut fast, attach).await;
    let mut out = Vec::new();
    let channel = until(&mut fast, &mut out, |e, _| match e {
        Event::Json(ServerMessage::Attached { channel, .. }) => Some(*channel),
        _ => None,
    })
    .await;
    send(&mut fast, ClientMessage::Input { channel, data: "\r".into() }).await;
    // The other client keeps up while `slow` reads nothing at all.
    tokio::time::timeout(Duration::from_secs(60), seen_with_resync(&mut fast, "END-MARK")).await.unwrap();
    assert!(seen_with_resync(&mut slow, "END-MARK").await, "the slow client was resynced");
}

#[cfg(unix)]
#[tokio::test]
async fn sizes_are_clamped_and_unread_input_is_bounded() {
    let h = Harness::start("").await;
    h.setup().await;
    let token = h.device_token().await;
    let tiny = h.create(&token, json!({"command": ["sleep", "30"], "cols": 0, "rows": 0})).await;
    assert_eq!((tiny.cols, tiny.rows), (2, 1));
    let huge = h.create(&token, json!({"command": ["sleep", "30"], "cols": 65535, "rows": 65535})).await;
    assert_eq!((huge.cols, huge.rows), (1000, 500));

    // `sleep` reads nothing: once 4 MiB wait, more input is refused with an error.
    let mut ws = h.ws(&token).await;
    send(&mut ws, ClientMessage::Attach { session: tiny.id.clone(), cols: 80, rows: 24 }).await;
    let mut out = Vec::new();
    let channel = until(&mut ws, &mut out, |e, _| match e {
        Event::Json(ServerMessage::Attached { channel, .. }) => Some(*channel),
        _ => None,
    })
    .await;
    let chunk = vec![b'x'; 1000 << 10];
    for _ in 0..6 {
        ws.send(Message::binary(frame(channel, &chunk))).await.unwrap();
    }
    let refused = until(&mut ws, &mut out, |e, _| match e {
        Event::Json(ServerMessage::Error { code, message }) => Some((*code, message.clone())),
        _ => None,
    })
    .await;
    assert_eq!(refused.0, redshell_protocol::ErrorCode::Conflict, "{}", refused.1);
    for session in [&tiny, &huge] {
        h.http.delete(h.url(&format!("/api/sessions/{}", session.id))).bearer_auth(&token).send().await.unwrap();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn sessions_outlive_clients_and_report_exit() {
    let h = Harness::start("").await;
    h.setup().await;
    let token = h.device_token().await;
    let mut ws = h.ws(&token).await;
    send(&mut ws, ClientMessage::Subscribe { sessions: true, events: true }).await;
    let session = h.create(&token, json!({"command": ["sh", "-c", "printf 'done\\a'; exit 3"], "name": "job"})).await;
    let mut out = Vec::new();
    let exited = until(&mut ws, &mut out, |e, _| match e {
        Event::Json(ServerMessage::SessionUpdated { session: s }) if s.id == session.id && s.exit.is_some() => {
            Some(s.clone())
        }
        _ => None,
    })
    .await;
    assert_eq!(exited.exit.unwrap().code, Some(3));
    assert_eq!(exited.name.as_deref(), Some("job"));
    drop(ws);
    // Still listed, with its final screen, until killed.
    let mut late = h.ws(&token).await;
    send(&mut late, ClientMessage::Attach { session: session.id.clone(), cols: 80, rows: 24 }).await;
    let data = until(&mut late, &mut out, |e, _| match e {
        Event::Json(ServerMessage::Attached { snapshot, .. }) => Some(snapshot.data.clone()),
        _ => None,
    })
    .await;
    assert!(data.contains("done"));
}

#[cfg(unix)]
#[tokio::test]
async fn leaving_the_alt_screen_resyncs_clients_that_joined_on_it() {
    let h = Harness::start("").await;
    h.setup().await;
    let token = h.device_token().await;
    let script = "echo normal-line; printf '\\033[?1049hfull-screen'; read go; printf '\\033[?1049l'; sleep 10";
    let session = h.create(&token, json!({"command": ["sh", "-c", script]})).await;
    screen_with(&h, &token, &session.id, "full-screen").await;

    let mut ws = h.ws(&token).await;
    send(&mut ws, ClientMessage::Attach { session: session.id.clone(), cols: 80, rows: 24 }).await;
    let mut out = Vec::new();
    let (channel, attached) = until(&mut ws, &mut out, |e, _| match e {
        Event::Json(ServerMessage::Attached { channel, snapshot, .. }) => Some((*channel, snapshot.clone())),
        _ => None,
    })
    .await;
    assert!(attached.modes.alt_screen && !attached.data.contains("normal-line"));
    send(&mut ws, ClientMessage::Input { channel, data: "\r".into() }).await;
    let resync = until(&mut ws, &mut out, |e, _| match e {
        Event::Json(ServerMessage::Snapshot { snapshot, .. }) => Some(snapshot.clone()),
        _ => None,
    })
    .await;
    assert!(!resync.modes.alt_screen);
    assert!(resync.data.contains("normal-line"), "{:?}", resync.data);
}

/// Attaches to a session and reads until its screen shows `needle`.
#[cfg(unix)]
async fn screen_with(h: &Harness, token: &str, session: &str, needle: &str) -> String {
    let mut ws = h.ws(token).await;
    send(&mut ws, ClientMessage::Attach { session: session.into(), cols: 1000, rows: 24 }).await;
    let mut out = Vec::new();
    until(&mut ws, &mut out, |e, out| match e {
        Event::Json(ServerMessage::Attached { snapshot, .. }) if snapshot.data.contains(needle) => {
            Some(snapshot.data.clone())
        }
        _ => contains(out, needle).then(|| String::from_utf8_lossy(out).into_owned()),
    })
    .await
}

/// Reads until an approval is requested; its id.
async fn requested(ws: &mut Ws, out: &mut Vec<u8>) -> String {
    until(ws, out, |e, _| match e {
        Event::Json(ServerMessage::ApprovalRequested { approval }) => Some(approval.id.clone()),
        _ => None,
    })
    .await
}

/// A fake agent: prints its arguments and hook URL, then waits.
#[cfg(unix)]
fn fake_agent(dir: &std::path::Path, name: &str) -> String {
    use std::os::unix::fs::PermissionsExt as _;
    let path = dir.join(name);
    std::fs::write(&path, "#!/bin/sh\nprintf 'ARGS=%s URL=%s END\\n' \"$*\" \"$REDSHELL_HOOK_URL\"\nsleep 30\n")
        .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.display().to_string()
}

#[cfg(unix)]
#[tokio::test]
async fn claude_permission_requests_wait_for_a_client() {
    let bin = tempfile::tempdir().unwrap();
    let claude = fake_agent(bin.path(), "claude");
    let h = Harness::start(&format!(
        "[[agents.custom]]\nid = \"claude\"\nname = \"Claude Code\"\ncommand = \"{claude}\"\n"
    ))
    .await;
    h.setup().await;
    let token = h.device_token().await;
    let mut ws = h.ws(&token).await;
    send(&mut ws, ClientMessage::Subscribe { sessions: false, events: true }).await;
    let session = h.create(&token, json!({"profile": "agent:claude"})).await;
    assert_eq!(session.agent.as_deref(), Some("claude"));

    let settings_file = h.dir.path().join(format!("run/claude-{}.json", session.id));
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(&settings_file).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(&settings_file).unwrap()).unwrap();
    let hook_url = settings["hooks"]["PermissionRequest"][0]["hooks"][0]["url"].as_str().unwrap().to_owned();
    assert!(hook_url.starts_with(&format!("http://{}/claude/{}/", h.server.hook_addr, session.id)));

    let request = json!({
        "session_id": "abc", "cwd": "/tmp", "hook_event_name": "PermissionRequest", "tool_name": "Bash",
        "tool_input": {"command": "mkdir zz_probe", "description": "Make a folder"},
        "permission_suggestions": [{"type": "addRules", "rules": [{"toolName": "Bash", "ruleContent": "mkdir:*"}], "behavior": "allow", "destination": "localSettings"}]
    });
    let http = h.http.clone();
    let (url, body) = (hook_url.clone(), request.clone());
    let held = tokio::spawn(async move { http.post(url).json(&body).send().await.unwrap().text().await.unwrap() });

    let mut out = Vec::new();
    let approval = until(&mut ws, &mut out, |e, _| match e {
        Event::Json(ServerMessage::ApprovalRequested { approval }) => Some(approval.clone()),
        _ => None,
    })
    .await;
    assert_eq!((approval.tool.as_str(), approval.summary.as_str()), ("Bash", "mkdir zz_probe"));
    assert_eq!(approval.description.as_deref(), Some("Make a folder"));
    assert!(approval.permission_suggestions.is_some());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!held.is_finished(), "the hook waits for an answer");
    let decision = redshell_protocol::ApprovalDecision::Allow;
    send(&mut ws, ClientMessage::Approve { approval: approval.id.clone(), decision, message: None }).await;
    let reply: Value = serde_json::from_str(&held.await.unwrap()).unwrap();
    assert_eq!(reply["hookSpecificOutput"]["hookEventName"], "PermissionRequest");
    assert_eq!(reply["hookSpecificOutput"]["decision"]["behavior"], "allow");
    let answered_by = until(&mut ws, &mut out, |e, _| match e {
        Event::Json(ServerMessage::ApprovalResolved { answered_by, .. }) => Some(answered_by.clone()),
        _ => None,
    })
    .await;
    assert_eq!(answered_by.as_deref(), Some("test"));

    // Answered in Claude's own dialog: the hook of that very call settles the held request with no
    // decision; a parallel request and another call's hook leave it alone.
    let hold = |body: Value| {
        let (http, url) = (h.http.clone(), hook_url.clone());
        tokio::spawn(async move { http.post(url).json(&body).send().await.unwrap().text().await.unwrap() })
    };
    let first = hold(request.clone());
    let first_id = requested(&mut ws, &mut out).await;
    let mut parallel = request.clone();
    parallel["tool_input"] = json!({"command": "ls", "description": "List"});
    let second = hold(parallel);
    let second_id = requested(&mut ws, &mut out).await;
    let post_tool = |tool_input: Value| json!({"hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_input": tool_input, "tool_response": {}});
    let other_call = post_tool(json!({"command": "pwd"}));
    assert_eq!(h.http.post(&hook_url).json(&other_call).send().await.unwrap().status(), StatusCode::OK);
    // The same input with its keys in another order.
    let this_call = post_tool(json!({"description": "Make a folder", "command": "mkdir zz_probe"}));
    assert_eq!(h.http.post(&hook_url).json(&this_call).send().await.unwrap().status(), StatusCode::OK);
    assert_eq!(first.await.unwrap(), "", "no decision: Claude keeps its own answer");
    let (id, by) = until(&mut ws, &mut out, |e, _| match e {
        Event::Json(ServerMessage::ApprovalResolved { id, answered_by, .. }) => Some((id.clone(), answered_by.clone())),
        _ => None,
    })
    .await;
    assert_eq!((id, by.as_deref()), (first_id, Some("terminal")));
    assert!(!second.is_finished(), "the parallel request still waits");

    let stop = json!({"hook_event_name": "Stop", "last_assistant_message": "All done."});
    h.http.post(&hook_url).json(&stop).send().await.unwrap();
    assert_eq!(second.await.unwrap(), "", "Stop settles every request");
    let id = until(&mut ws, &mut out, |e, _| match e {
        Event::Json(ServerMessage::ApprovalResolved { id, .. }) => Some(id.clone()),
        _ => None,
    })
    .await;
    assert_eq!(id, second_id);
    let finished = until(&mut ws, &mut out, |e, _| match e {
        Event::Json(ServerMessage::Event { event }) if event.kind == redshell_protocol::EventKind::Finished => {
            Some(event.clone())
        }
        _ => None,
    })
    .await;
    assert_eq!(finished.body.as_deref(), Some("All done."));

    // A wrong token, and the public port, know nothing of hooks.
    let wrong = hook_url.rsplit_once('/').unwrap().0.to_owned() + "/wrong-token";
    assert_eq!(h.http.post(&wrong).json(&stop).send().await.unwrap().status(), StatusCode::NOT_FOUND);
    let unread = h.http.post(&wrong).header("content-type", "application/json").body("not json").send().await;
    assert_eq!(unread.unwrap().status(), StatusCode::NOT_FOUND, "the token is checked before the body is read");
    let huge = json!({"hook_event_name": "Notification", "message": "x".repeat(1 << 20)});
    assert_eq!(h.http.post(&hook_url).json(&huge).send().await.unwrap().status(), StatusCode::PAYLOAD_TOO_LARGE);
    let path = hook_url.split_once(&h.server.hook_addr.to_string()).unwrap().1;
    let public = h.http.post(h.url(path)).json(&request).send().await.unwrap();
    assert_eq!(public.status(), StatusCode::METHOD_NOT_ALLOWED);

    // Killing the session removes its settings file.
    h.http.delete(h.url(&format!("/api/sessions/{}", session.id))).bearer_auth(&token).send().await.unwrap();
    assert!(!settings_file.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn codex_turns_finish_through_notify() {
    let bin = tempfile::tempdir().unwrap();
    let codex = fake_agent(bin.path(), "codex");
    let h =
        Harness::start(&format!("[[agents.custom]]\nid = \"codex\"\nname = \"Codex\"\ncommand = \"{codex}\"\n")).await;
    h.setup().await;
    let token = h.device_token().await;
    let session = h.create(&token, json!({"profile": "agent:codex", "cols": 1000})).await;
    let screen = screen_with(&h, &token, &session.id, " END").await;
    let line = screen.lines().find(|l| l.contains(" END")).unwrap();
    assert!(line.contains("ARGS=-c notify=["), "{line}");
    assert!(line.contains("\"hook\",\"codex\"]"), "{line}");
    let url = line.split("URL=").nth(1).unwrap().split(' ').next().unwrap();
    assert!(url.starts_with(&format!("http://{}/codex/{}/", h.server.hook_addr, session.id)));

    let payload = json!({"type": "agent-turn-complete", "last-assistant-message": "Patched it.", "thread-id": "t"});
    // The user's own notify program, which ours replaces on Codex's command line and runs in turn.
    let codex_home = tempfile::tempdir().unwrap();
    let ran = codex_home.path().join("ran");
    let notify = format!("notify = [\"sh\", \"-c\", \"printf %s \\\"$1\\\" > '{}'\", \"notify\"]\n", ran.display());
    std::fs::write(codex_home.path().join("config.toml"), notify).unwrap();
    // As Codex runs it: the notify program with the payload appended.
    let (url, payload, home) = (url.to_owned(), payload.to_string(), codex_home.path().to_owned());
    let sent = payload.clone();
    let status = tokio::task::spawn_blocking(move || {
        std::process::Command::new(env!("CARGO_BIN_EXE_redshell-server"))
            .args(["hook", "codex", &sent])
            .env(redshell_server::HOOK_URL_ENV, url)
            .env("CODEX_HOME", home)
            .status()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(status.success());
    assert_eq!(std::fs::read_to_string(&ran).unwrap(), payload, "the user's notify ran with the payload");
    let list: Vec<SessionInfo> =
        h.http.get(h.url("/api/sessions")).bearer_auth(&token).send().await.unwrap().json().await.unwrap();
    assert_eq!(list[0].agent_state, Some(redshell_protocol::AgentState::Finished));
    assert_eq!(list[0].last_message.as_deref(), Some("Patched it."));
}
