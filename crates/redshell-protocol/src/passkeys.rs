//! Passkeys (WebAuthn): signing in with one, managing them, and
//! passkey-only sign-in.
//!
//! Each ceremony has two steps. `…/begin` returns a [`PasskeyChallenge`]:
//! hand its `options` to `navigator.credentials.create()` (registering) or
//! `.get()` (signing in), with base64url strings turned into bytes as
//! WebAuthn's JSON form says (`PublicKeyCredential.parseCreationOptionsFromJSON`
//! and `parseRequestOptionsFromJSON`). `…/finish` takes the `ceremony` back
//! with the credential the browser made, in its JSON form (`toJSON()`).
//! A ceremony can be finished once, within five minutes.

use serde::{Deserialize, Serialize};

/// `POST /api/auth/passkey/begin` and `POST /api/account/passkeys/begin`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PasskeyChallenge {
    pub ceremony: String,
    /// `{publicKey: …}` for WebAuthn. Sign-in asks for a discoverable
    /// passkey with no `allowCredentials`, so no name is needed; a client
    /// that offers passkeys in the name field's autofill adds `mediation:
    /// "conditional"` itself.
    pub options: serde_json::Value,
}

/// `POST /api/auth/passkey/finish`. Without `device_name` the browser gets
/// a session cookie; with it, the response carries a device token.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PasskeySignInRequest {
    pub ceremony: String,
    pub credential: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub device_name: Option<String>,
}

/// `POST /api/account/passkeys/finish`: registers the new passkey.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct RegisterPasskeyRequest {
    pub ceremony: String,
    pub credential: serde_json::Value,
    /// What the user calls it (`iPhone`, `YubiKey`); 1 to 64 characters.
    /// Without one it is named after the browser that registered it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub name: Option<String>,
}

/// A registered passkey (`GET /api/account/passkeys`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Passkey {
    pub id: i64,
    pub name: String,
    pub created_at: i64,
    /// Last sign-in with it; `null` before the first.
    pub last_used_at: Option<i64>,
}

/// `PATCH /api/account/passkeys/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct RenamePasskeyRequest {
    pub name: String,
}

/// `PUT /api/account/passkey-only`. Turning it on needs at least one
/// passkey; while it is on, password sign-in answers `passkey_required`
/// and the last passkey cannot be revoked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PasskeyOnlyRequest {
    pub enabled: bool,
}

/// `GET /api/account`: the signed-in user and how they sign in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Account {
    pub id: i64,
    pub username: String,
    pub created_at: i64,
    /// Password sign-in is off for this user.
    pub passkey_only: bool,
    /// How many passkeys the user has.
    pub passkeys: u32,
    /// Whether this server offers passkeys (it needs an https `public_url`).
    pub passkeys_available: bool,
    /// Until when this sign-in's last re-authentication holds; absent when
    /// a change that needs one would answer `reauth_required`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub reauth_expires_at: Option<i64>,
}
