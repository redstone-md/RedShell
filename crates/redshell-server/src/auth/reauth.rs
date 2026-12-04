//! Re-authentication: a signed-in browser or device proves again who it is
//! before a change that could hand the account to whoever holds a stolen
//! or forgotten session: adding or removing a passkey, turning
//! passkey-only sign-in on or off, approving a pairing, signing out another
//! browser or device, and changing the password of a passkey-only account.
//!
//! Signing in with a password or a passkey counts, as does `POST
//! /api/auth/reauth` with either; each holds for [`REAUTH_TTL`]. A device
//! that was paired has proved nothing itself, so it starts without one.
//! The password does not count for a passkey-only account.

use std::time::{Duration, Instant};

use redshell_protocol::{PasskeyChallenge, ReauthRequest, ReauthResponse};
use serde_json::Value;
use webauthn_rs::prelude::Passkey;

use super::{Auth, AuthError, Client, Principal, password, user_key};
use crate::now_ms;
use crate::store::AuditEvent;

/// How long a re-authentication holds.
pub const REAUTH_TTL: Duration = Duration::from_secs(5 * 60);

impl Principal {
    /// Until when its last re-authentication holds, if it still does.
    pub fn reauth_expires_at(&self) -> Option<i64> {
        self.reauth_at.map(|at| at + REAUTH_TTL.as_millis() as i64).filter(|until| *until > now_ms())
    }
}

impl Auth {
    /// `reauth_required` unless `principal` re-authenticated recently.
    pub(super) fn require_reauth(&self, principal: &Principal) -> Result<(), AuthError> {
        principal.reauth_expires_at().map(drop).ok_or(AuthError::ReauthRequired)
    }

    /// Checks the password or passkey answer again and stamps the sign-in.
    /// Failures count against the user's backoff like a wrong password.
    pub async fn reauth(
        &self,
        principal: &Principal,
        req: ReauthRequest,
        client: &Client,
    ) -> Result<ReauthResponse, AuthError> {
        let user = &principal.user;
        let key = user_key(&user.username);
        self.user_limiter.check(&key, Instant::now()).map_err(AuthError::RateLimited)?;
        let checked = match req {
            ReauthRequest::Password { password } => self.password_again(principal, password).await,
            ReauthRequest::Passkey { ceremony, credential } => self.passkey_again(principal, &ceremony, credential),
        };
        let ip = Some(client.ip.as_str());
        match checked {
            Ok(method) => {
                let now = now_ms();
                self.store.stamp_reauth(principal.credential, now)?;
                self.store.audit(AuditEvent::Reauthenticated, Some(user.id), Some(&user.username), ip, method);
                Ok(ReauthResponse { reauth_expires_at: now + REAUTH_TTL.as_millis() as i64 })
            }
            Err(err @ (AuthError::InvalidCredentials | AuthError::PasskeyRejected(_))) => {
                self.user_limiter.failure(&key, Instant::now());
                let detail = err.to_string();
                self.store.audit(AuditEvent::ReauthFailed, Some(user.id), Some(&user.username), ip, &detail);
                Err(err)
            }
            Err(err) => Err(err),
        }
    }

    async fn password_again(&self, principal: &Principal, password: String) -> Result<&'static str, AuthError> {
        let _turn = self.account_checks.enter().await?;
        let record = self.store.user_by_id(principal.user.id)?.ok_or(AuthError::InvalidCredentials)?;
        if record.passkey_only {
            return Err(AuthError::PasskeyRequired);
        }
        if password::verify(password, Some(record.password_hash)).await {
            Ok("password")
        } else {
            Err(AuthError::InvalidCredentials)
        }
    }

    fn passkey_again(&self, principal: &Principal, ceremony: &str, answer: Value) -> Result<&'static str, AuthError> {
        let result = self
            .relying_party()?
            .finish_reauth(ceremony, principal.credential, answer)
            .map_err(|err| AuthError::PasskeyRejected(err.to_string()))?;
        let stored = self.store.find_passkey(result.cred_id().as_ref())?;
        let stored = stored
            .filter(|s| s.user.id == principal.user.id)
            .ok_or_else(|| AuthError::PasskeyRejected("that passkey is not one of this account's".into()))?;
        let mut passkey: Passkey = serde_json::from_str(&stored.credential).map_err(anyhow::Error::from)?;
        let changed = passkey.update_credential(&result) == Some(true);
        let updated = changed.then(|| serde_json::to_string(&passkey)).transpose().map_err(anyhow::Error::from)?;
        self.store.passkey_used(stored.id, updated.as_deref())?;
        Ok("passkey")
    }

    /// A challenge for one of the user's passkeys, to re-authenticate with.
    pub fn start_passkey_reauth(&self, principal: &Principal) -> Result<PasskeyChallenge, AuthError> {
        let relying_party = self.relying_party()?;
        let passkeys = self.store.passkey_credentials(principal.user.id)?;
        let passkeys: Vec<Passkey> = passkeys
            .iter()
            .map(|json| serde_json::from_str(json))
            .collect::<Result<_, _>>()
            .map_err(anyhow::Error::from)?;
        if passkeys.is_empty() {
            return Err(AuthError::Conflict("this account has no passkey; use the password".into()));
        }
        Ok(relying_party.start_reauth(principal.credential, &passkeys)?.into())
    }
}
