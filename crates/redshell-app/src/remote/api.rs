//! The server's REST API (`/api/*`, see `docs/REMOTE.md`), with the wire
//! types of `redshell-protocol`. Every call needs the tokio runtime: run
//! it through [`super::runtime::spawn`].

use std::fmt;
use std::time::Duration;

use redshell_protocol::{
    ApiError, ApprovalAnswer, CreateSessionRequest, ErrorCode, PairRequest, PairStarted, PairStatus, Profile,
    RenameSessionRequest, ServerInfo, SessionInfo, SignInRequest, SignInResponse, SshHost,
};
use reqwest::{Method, Url};
use serde::Serialize;
use serde::de::DeserializeOwned;
use zeroize::Zeroizing;

use super::ServerUrl;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// Why a call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiFailure {
    /// The server answered with an error.
    Refused(ApiError),
    /// No answer: the network, the name, TLS, or a timeout.
    Unreachable(String),
    /// An answer this client can't read.
    Unexpected(String),
}

impl ApiFailure {
    /// The server's error code, when it answered with one.
    pub fn code(&self) -> Option<ErrorCode> {
        match self {
            Self::Refused(error) => Some(error.code),
            _ => None,
        }
    }
}

impl fmt::Display for ApiFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(error) => f.write_str(&error.message),
            Self::Unreachable(why) => write!(f, "Can't reach the server: {why}"),
            Self::Unexpected(why) => write!(f, "Unexpected answer from the server: {why}"),
        }
    }
}

impl std::error::Error for ApiFailure {}

/// `err` and its causes, as one line.
pub(crate) fn describe(err: &(dyn std::error::Error + 'static)) -> String {
    let mut text = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        let line = cause.to_string();
        if !text.contains(&line) {
            text = format!("{text}: {line}");
        }
        source = cause.source();
    }
    text
}

/// A REST client for one server, signed in with a device token or not.
#[derive(Clone)]
pub struct Api {
    url: ServerUrl,
    http: reqwest::Client,
    token: Option<Zeroizing<String>>,
}

impl Api {
    pub fn new(url: ServerUrl, token: Option<Zeroizing<String>>) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("RedShell/", env!("CARGO_PKG_VERSION")))
            .timeout(REQUEST_TIMEOUT)
            .build()
            .unwrap_or_default();
        Self { url, http, token }
    }

    pub fn url(&self) -> &ServerUrl {
        &self.url
    }

    /// What the server is and whether it needs setting up; open to all.
    pub async fn info(&self) -> Result<ServerInfo, ApiFailure> {
        self.call(Method::GET, &["auth", "info"], None::<&()>).await
    }

    /// Signs in as this device with a name and password; the response
    /// carries the device token.
    pub async fn sign_in(&self, request: &SignInRequest) -> Result<SignInResponse, ApiFailure> {
        self.call(Method::POST, &["auth", "sign-in"], Some(request)).await
    }

    /// Revokes this device's token on the server.
    pub async fn sign_out(&self) -> Result<(), ApiFailure> {
        self.call_empty(Method::POST, &["auth", "sign-out"], None::<&()>).await
    }

    /// Asks for a pairing request: a code to type in a signed-in browser.
    pub async fn start_pairing(&self, request: &PairRequest) -> Result<PairStarted, ApiFailure> {
        self.call(Method::POST, &["pair"], Some(request)).await
    }

    /// Where pairing request `started` is; approved once, with the token.
    pub async fn poll_pairing(&self, started: &PairStarted) -> Result<PairStatus, ApiFailure> {
        let request = self.http.get(self.url.api(&["pair", &started.id])).bearer_auth(&started.poll_secret);
        read(request.send().await).await
    }

    pub async fn profiles(&self) -> Result<Vec<Profile>, ApiFailure> {
        self.call(Method::GET, &["profiles"], None::<&()>).await
    }

    pub async fn sessions(&self) -> Result<Vec<SessionInfo>, ApiFailure> {
        self.call(Method::GET, &["sessions"], None::<&()>).await
    }

    pub async fn create_session(&self, request: &CreateSessionRequest) -> Result<SessionInfo, ApiFailure> {
        self.call(Method::POST, &["sessions"], Some(request)).await
    }

    /// Names session `id`, or gives it its title back with `None`.
    pub async fn rename_session(&self, id: &str, name: Option<String>) -> Result<SessionInfo, ApiFailure> {
        self.call(Method::PATCH, &["sessions", id], Some(&RenameSessionRequest { name })).await
    }

    /// Kills session `id`.
    pub async fn kill_session(&self, id: &str) -> Result<(), ApiFailure> {
        self.call_empty(Method::DELETE, &["sessions", id], None::<&()>).await
    }

    pub async fn answer_approval(&self, id: &str, answer: &ApprovalAnswer) -> Result<(), ApiFailure> {
        self.call_empty(Method::POST, &["approvals", id], Some(answer)).await
    }

    /// Saves a new SSH host; `conflict` when one has its name.
    pub async fn create_host(&self, host: &SshHost) -> Result<SshHost, ApiFailure> {
        self.call(Method::POST, &["hosts"], Some(host)).await
    }

    /// Saves `host` over the server's host `name`.
    pub async fn replace_host(&self, name: &str, host: &SshHost) -> Result<SshHost, ApiFailure> {
        self.call(Method::PUT, &["hosts", name], Some(host)).await
    }

    async fn call<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &[&str],
        body: Option<&impl Serialize>,
    ) -> Result<T, ApiFailure> {
        read(self.request(method, self.url.api(path), body)?.send().await).await
    }

    /// A call answered with `{}`.
    async fn call_empty(&self, method: Method, path: &[&str], body: Option<&impl Serialize>) -> Result<(), ApiFailure> {
        self.call::<serde::de::IgnoredAny>(method, path, body).await.map(drop)
    }

    fn request(
        &self,
        method: Method,
        url: Url,
        body: Option<&impl Serialize>,
    ) -> Result<reqwest::RequestBuilder, ApiFailure> {
        let mut request = self
            .http
            .request(method, url)
            .header(redshell_protocol::CHANGE_HEADER, redshell_protocol::CHANGE_HEADER_VALUE);
        if let Some(token) = &self.token {
            request = request.bearer_auth(token.as_str());
        }
        if let Some(body) = body {
            let json = serde_json::to_vec(body).map_err(|err| ApiFailure::Unexpected(err.to_string()))?;
            request = request.header(reqwest::header::CONTENT_TYPE, "application/json").body(json);
        }
        Ok(request)
    }
}

/// The JSON body of a response, or the error it reports.
async fn read<T: DeserializeOwned>(sent: reqwest::Result<reqwest::Response>) -> Result<T, ApiFailure> {
    let response = sent.map_err(|err| ApiFailure::Unreachable(describe(&err)))?;
    let status = response.status();
    let body = response.bytes().await.map_err(|err| ApiFailure::Unreachable(describe(&err)))?;
    if status.is_success() {
        return serde_json::from_slice(&body).map_err(|err| ApiFailure::Unexpected(err.to_string()));
    }
    match serde_json::from_slice::<ApiError>(&body) {
        Ok(error) => Err(ApiFailure::Refused(error)),
        Err(_) => Err(ApiFailure::Unexpected(format!("HTTP {status}"))),
    }
}
