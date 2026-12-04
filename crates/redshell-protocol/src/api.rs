//! REST bodies: server info, setup, sign-in, the account and errors.

use serde::{Deserialize, Serialize};

/// `GET /api/auth/info`, open to everyone: what a client needs before it
/// signs in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ServerInfo {
    /// `redshell-server` version.
    pub version: String,
    /// [`crate::PROTOCOL_VERSION`] of the server.
    pub protocol_version: u32,
    /// No account exists yet: the setup link from the server log creates one.
    pub setup_required: bool,
    /// Shortest password accepted (the only rule).
    pub min_password_length: u32,
    /// Passkey sign-in is offered (the server has an https `public_url`).
    #[serde(default)]
    pub passkeys: bool,
}

/// `POST /api/setup`: creates the first account with the one-time code
/// from the server log, and signs the browser in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SetupRequest {
    pub code: String,
    pub username: String,
    pub password: String,
}

/// `POST /api/auth/sign-in`. Without `device_name` the browser gets a
/// session cookie; with it, the response carries a bearer device token for
/// that device (the desktop) and no cookie is set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SignInRequest {
    pub username: String,
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub device_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SignInResponse {
    pub user: User,
    /// Bearer token (`Authorization: Bearer …`), shown once. Only when the
    /// request named a device.
    pub device_token: Option<String>,
}

/// `GET /api/auth/me`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct User {
    pub id: i64,
    pub username: String,
    pub created_at: i64,
}

/// `POST /api/auth/reauth`: proves again who is signed in, before a change
/// that needs it (adding or removing a passkey, passkey-only sign-in on or
/// off, approving a pairing, signing out another browser or device, and a
/// password change of a passkey-only account). It holds for five minutes.
/// The password works unless the account signs in with passkeys only; a
/// passkey answers the challenge of `POST /api/auth/reauth/passkey/begin`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum ReauthRequest {
    Password {
        password: String,
    },
    Passkey {
        ceremony: String,
        /// The browser's answer, in its JSON form (`toJSON()`).
        credential: serde_json::Value,
    },
}

/// The answer to [`ReauthRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ReauthResponse {
    /// Until when changes that need a re-authentication go through.
    pub reauth_expires_at: i64,
}

/// `POST /api/account/password`. Signs out every other browser and device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

/// A device signed in with a bearer token (`GET /api/account/devices`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Device {
    pub id: i64,
    pub name: String,
    pub created_at: i64,
    pub last_seen_at: i64,
    pub last_ip: Option<String>,
    /// The device making this request.
    pub current: bool,
}

/// A signed-in browser (`GET /api/account/sessions`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct BrowserSession {
    pub id: i64,
    /// The browser and system it signed in from (`Safari on iPhone`), as
    /// its User-Agent said; also who answered an approval from it.
    #[serde(default)]
    pub name: String,
    pub created_at: i64,
    pub last_seen_at: i64,
    pub expires_at: i64,
    pub last_ip: Option<String>,
    pub user_agent: Option<String>,
    /// The browser making this request.
    pub current: bool,
}

/// `GET /api/fs/folders?path=<absolute folder>`: the folders in a folder
/// on the server, for completing paths. Files are not listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct FolderListing {
    /// The folder listed, as given.
    pub path: String,
    /// Names of its subfolders, sorted.
    pub folders: Vec<String>,
    /// More folders exist than were listed.
    pub truncated: bool,
}

/// Body of every error response, and of WebSocket `error` messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
    /// With `rate_limited`: seconds until the next attempt is accepted
    /// (also in the `Retry-After` header).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub retry_after_secs: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The request is malformed or a value is out of range.
    BadRequest,
    /// Wrong username or password; the same for an unknown user.
    InvalidCredentials,
    /// Not signed in, or the session or token is no longer valid.
    Unauthorized,
    /// Signed in, but not allowed (a foreign Origin, an expired setup code).
    Forbidden,
    NotFound,
    /// The thing exists already, or setup was done.
    Conflict,
    /// Too many failed sign-ins; see `retry_after_secs`.
    RateLimited,
    /// The right password, but the account signs in with passkeys only.
    PasskeyRequired,
    /// The change needs a recent re-authentication: `POST /api/auth/reauth`
    /// with the password or a passkey, then the same request again.
    ReauthRequired,
    /// This server is not set up for it (passkeys without an https
    /// `public_url`).
    Unavailable,
    Internal,
}
