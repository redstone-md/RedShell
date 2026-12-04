//! Desktop pairing: a device asks for a sign-in and shows a short code; a
//! signed-in browser types that code and approves the device.
//!
//! 1. The device: `POST /api/pair` ([`PairRequest`] → [`PairStarted`]),
//!    shows `code` and opens `url` in a browser.
//! 2. The browser, signed in: the user types the code; `GET
//!    /api/pair/{code}` → [`PairingInfo`], then `POST
//!    /api/pair/{code}/approve` or `/reject`. A code never comes from a
//!    link: the pairing page has no code in its address.
//! 3. The device polls `GET /api/pair/{id}` with `Authorization: Bearer
//!    <poll_secret>` → [`PairStatus`] until it is approved (the device
//!    token comes once) or rejected. A request expires after 10 minutes;
//!    then, and for a wrong secret, the poll answers `not_found`.

use serde::{Deserialize, Serialize};

use crate::api::User;

/// `POST /api/pair`, open to everyone and rate-limited.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PairRequest {
    /// What the device calls itself, shown when approving (1 to 100
    /// characters); it becomes the device's name.
    pub device_name: String,
    /// Its system (`macOS`, `Windows`, `Linux`), shown when approving.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub platform: Option<String>,
}

/// The new request, for the device only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PairStarted {
    /// For polling.
    pub id: String,
    /// What the user types in the browser: `KX7-4MP`.
    pub code: String,
    /// Proves the poller started the request. Never shown.
    pub poll_secret: String,
    pub expires_at: i64,
    /// The pairing page to open in a browser (`<public_url>/pair`).
    pub url: String,
}

/// `GET /api/pair/{id}`: where the device's request is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PairStatus {
    Pending,
    Rejected,
    /// Signed in as `user`; `device_token` is the bearer token, returned
    /// this one time.
    Approved {
        user: User,
        device_token: String,
    },
}

/// `GET /api/pair/{code}`: the waiting request a typed code names, for the
/// user to check before approving. Someone may have sent the user a code
/// of a request they started themselves: the page warns that approving
/// signs that device in as the user, shows where the request came from
/// and whether that is where the user is, and says the device's name is
/// what the device calls itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PairingInfo {
    pub code: String,
    /// Named by the device itself: anyone can call a device anything.
    pub device_name: String,
    pub platform: Option<String>,
    /// The address the request came from.
    pub ip: String,
    /// The request came from the address of the browser asking (for IPv6,
    /// the same /64). When it did not, the device is somewhere else.
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<bool>", optional))]
    pub same_address: bool,
    pub created_at: i64,
    pub expires_at: i64,
}
