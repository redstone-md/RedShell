//! WebAuthn ceremonies for passkeys, on `webauthn-rs`.
//!
//! The relying party is `server.public_url`: its host is the RP ID and the
//! URL the only accepted origin. Passkeys need a secure context, so they
//! are off unless that URL is `https`, or `http://localhost` for
//! development.
//!
//! Every ceremony's state stays on the server under a random id that the
//! client sends back with its answer. A state is used at most once, lasts
//! [`CEREMONY_TTL`], and a registration is bound to the browser or device
//! that started it. Registration asks for a discoverable credential, so a
//! sign-in needs no name: the authenticator says whose passkey it is.
//!
//! Starting a sign-in needs no account, so sign-ins and registrations are
//! kept apart, each client address holds a few sign-ins at most (its
//! oldest goes first), and when strangers have filled the rest new
//! sign-ins wait for those to expire.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use redshell_protocol::{PasskeyChallenge, PasskeySignInRequest, RegisterPasskeyRequest, User};
use serde_json::Value;
use webauthn_rs::prelude::{
    CredentialID, DiscoverableAuthentication, Passkey, PasskeyRegistration, PublicKeyCredential,
    RegisterPublicKeyCredential, Url, Uuid, Webauthn, WebauthnBuilder,
};
use webauthn_rs_proto::ResidentKeyRequirement;

use super::{Auth, AuthError, Client, Principal, SignedIn, device_name, ip_key, secret, user_agent};
use crate::store::{AuditEvent, Credential, Removal};

/// How long a ceremony can be finished.
const CEREMONY_TTL: Duration = Duration::from_secs(5 * 60);

/// Ceremonies of one kind in flight, each with who started it: a client
/// address or a credential.
struct Ceremonies<S> {
    map: Mutex<HashMap<String, Ceremony<S>>>,
    /// Live ceremonies one starter holds; its oldest goes first.
    per_starter: usize,
    /// Live ceremonies in all.
    total: usize,
}

struct Ceremony<S> {
    state: S,
    starter: String,
    expires: Instant,
}

impl<S> Ceremonies<S> {
    fn new(per_starter: usize, total: usize) -> Self {
        Self { map: Mutex::new(HashMap::new()), per_starter, total }
    }

    /// Keeps `state` under a new id; `None` while others fill every place.
    fn insert(&self, starter: String, state: S) -> Option<String> {
        let now = Instant::now();
        let mut map = self.map.lock();
        map.retain(|_, c| c.expires > now);
        let mine = map.iter().filter(|(_, c)| c.starter == starter);
        if mine.clone().count() >= self.per_starter
            && let Some(oldest) = mine.min_by_key(|(_, c)| c.expires).map(|(id, _)| id.clone())
        {
            map.remove(&oldest);
        }
        if map.len() >= self.total {
            return None;
        }
        let id = secret::new_token();
        map.insert(id.clone(), Ceremony { state, starter, expires: now + CEREMONY_TTL });
        Some(id)
    }

    /// The live ceremony `id` and who started it, removed: each is used once.
    fn take(&self, id: &str) -> Option<(S, String)> {
        let ceremony = self.map.lock().remove(id)?;
        (ceremony.expires > Instant::now()).then_some((ceremony.state, ceremony.starter))
    }
}

/// Why a ceremony did not complete.
#[derive(Debug, thiserror::Error)]
pub enum CeremonyError {
    #[error("too many passkey requests are open; try again in a few minutes")]
    Busy,
    #[error("the passkey request expired or was used already; try again")]
    Unknown,
    #[error("the browser's answer could not be read")]
    Malformed,
    #[error("the passkey was not accepted")]
    Rejected,
}

/// A started ceremony: its id, and the options for
/// `navigator.credentials.create()` or `.get()`.
pub struct Challenge {
    pub ceremony: String,
    pub options: Value,
}

/// The server's relying party and the ceremonies in flight.
pub struct Passkeys {
    webauthn: Webauthn,
    registrations: Ceremonies<Box<PasskeyRegistration>>,
    sign_ins: Ceremonies<Box<DiscoverableAuthentication>>,
}

impl Passkeys {
    /// The relying party for `public_origin` (scheme, host and port); an
    /// error says why passkeys are off for it.
    pub fn new(public_origin: Option<&str>) -> Result<Self, String> {
        const NEEDS: &str =
            "passkeys need server.public_url set to an https URL (or http://localhost while developing)";
        let origin = Url::parse(public_origin.ok_or(NEEDS)?).map_err(|_| NEEDS)?;
        let host = origin.host_str().ok_or(NEEDS)?.to_owned();
        let secure = origin.scheme() == "https" || (origin.scheme() == "http" && host == "localhost");
        if !secure || host.parse::<std::net::IpAddr>().is_ok() || host.starts_with('[') {
            return Err(NEEDS.into());
        }
        let webauthn = WebauthnBuilder::new(&host, &origin)
            .and_then(|b| b.rp_name("RedShell").timeout(CEREMONY_TTL).build())
            .map_err(|err| format!("passkeys: {err}"))?;
        Ok(Self { webauthn, registrations: Ceremonies::new(4, 256), sign_ins: Ceremonies::new(8, 512) })
    }

    /// Starts registering a passkey for the user with WebAuthn id `user`,
    /// from the browser or device `by`. `existing` passkeys are excluded, so
    /// an authenticator is not registered twice.
    pub fn start_registration(
        &self,
        user: Uuid,
        username: &str,
        by: Credential,
        existing: Vec<CredentialID>,
    ) -> Result<Challenge, StartError> {
        let exclude = (!existing.is_empty()).then_some(existing);
        let (mut options, state) = self.webauthn.start_passkey_registration(user, username, username, exclude)?;
        // Discoverable, so that signing in needs no name.
        if let Some(selection) = options.public_key.authenticator_selection.as_mut() {
            selection.resident_key = Some(ResidentKeyRequirement::Required);
            selection.require_resident_key = true;
        }
        let id = self.registrations.insert(starter(by), Box::new(state)).ok_or(CeremonyError::Busy)?;
        Ok(Challenge { ceremony: id, options: serde_json::to_value(options)? })
    }

    /// Finishes a registration started by `by`; the new passkey.
    pub fn finish_registration(&self, ceremony: &str, by: Credential, answer: Value) -> Result<Passkey, CeremonyError> {
        let state = match self.registrations.take(ceremony) {
            Some((state, started_by)) if started_by == starter(by) => state,
            _ => return Err(CeremonyError::Unknown),
        };
        let answer: RegisterPublicKeyCredential =
            serde_json::from_value(answer).map_err(|_| CeremonyError::Malformed)?;
        self.webauthn.finish_passkey_registration(&answer, &state).map_err(|err| {
            log::info!("passkey registration refused: {err}");
            CeremonyError::Rejected
        })
    }

    /// Starts a sign-in with any passkey of this server, for a client at `ip`.
    pub fn start_sign_in(&self, ip: &str) -> Result<Challenge, StartError> {
        let (mut options, state) = self.webauthn.start_discoverable_authentication()?;
        // webauthn-rs asks for conditional mediation (autofill); the sign-in button wants the
        // browser's dialog. A client that autofills sets `mediation` itself.
        options.mediation = None;
        let id = self.sign_ins.insert(ip.to_owned(), Box::new(state)).ok_or(CeremonyError::Busy)?;
        Ok(Challenge { ceremony: id, options: serde_json::to_value(options)? })
    }

    /// Reads a sign-in answer: the answer, the WebAuthn id of the user it
    /// claims and the credential id, for looking up the stored passkey.
    pub fn identify(&self, answer: Value) -> Result<(PublicKeyCredential, Uuid, Vec<u8>), CeremonyError> {
        let answer: PublicKeyCredential = serde_json::from_value(answer).map_err(|_| CeremonyError::Malformed)?;
        let (user, credential) =
            self.webauthn.identify_discoverable_authentication(&answer).map_err(|_| CeremonyError::Malformed)?;
        let credential = credential.to_vec();
        Ok((answer, user, credential))
    }

    /// Checks a sign-in answer against the stored `passkey`, and updates
    /// the passkey's counters. `true` when they changed and need saving.
    pub fn finish_sign_in(
        &self,
        ceremony: &str,
        answer: &PublicKeyCredential,
        passkey: &mut Passkey,
    ) -> Result<bool, CeremonyError> {
        let Some((state, _)) = self.sign_ins.take(ceremony) else { return Err(CeremonyError::Unknown) };
        let result = self.webauthn.finish_discoverable_authentication_v2(answer, *state, &*passkey).map_err(|err| {
            log::info!("passkey sign-in refused: {err}");
            CeremonyError::Rejected
        })?;
        Ok(passkey.update_credential(&result) == Some(true))
    }

    /// Drops the sign-in ceremony `id` (its answer named no known passkey).
    pub fn forget(&self, ceremony: &str) {
        self.sign_ins.take(ceremony);
    }
}

/// Who started a registration, as ceremonies record it.
fn starter(credential: Credential) -> String {
    format!("{credential:?}")
}

/// Why a ceremony could not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error(transparent)]
    Busy(#[from] CeremonyError),
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

impl From<webauthn_rs::prelude::WebauthnError> for StartError {
    fn from(err: webauthn_rs::prelude::WebauthnError) -> Self {
        Self::Failed(err.into())
    }
}

impl From<serde_json::Error> for StartError {
    fn from(err: serde_json::Error) -> Self {
        Self::Failed(err.into())
    }
}

impl From<StartError> for AuthError {
    fn from(err: StartError) -> Self {
        match err {
            StartError::Busy(_) => AuthError::RateLimited(Duration::from_secs(60)),
            StartError::Failed(err) => AuthError::Internal(err),
        }
    }
}

impl Auth {
    /// The relying party, or why passkeys are off on this server.
    fn relying_party(&self) -> Result<&Passkeys, AuthError> {
        self.passkeys.as_ref().map_err(|why| AuthError::Unavailable(why.clone()))
    }

    pub fn passkeys_available(&self) -> bool {
        self.passkeys.is_ok()
    }

    /// Starts a sign-in with any passkey. Throttled like password attempts
    /// from the same address.
    pub fn start_passkey_sign_in(&self, client: &Client) -> Result<PasskeyChallenge, AuthError> {
        let passkeys = self.relying_party()?;
        self.limiter.check(&ip_key(client), Instant::now()).map_err(AuthError::RateLimited)?;
        Ok(passkeys.start_sign_in(&client.ip)?.into())
    }

    /// Signs in with a passkey: a cookie, or a device token with a name.
    pub fn passkey_sign_in(&self, req: PasskeySignInRequest, client: &Client) -> Result<SignedIn, AuthError> {
        let passkeys = self.relying_party()?;
        let key = ip_key(client);
        self.limiter.check(&key, Instant::now()).map_err(AuthError::RateLimited)?;
        let device = req.device_name.as_deref().map(device_name).transpose()?;
        let user = match self.check_passkey(passkeys, &req) {
            Ok(user) => user,
            Err(err) => {
                self.limiter.failure(&key, Instant::now());
                self.store.audit(AuditEvent::SignInFailed, None, None, Some(&client.ip), &format!("passkey: {err}"));
                return Err(match err {
                    PasskeyFailure::Ceremony(err) => AuthError::PasskeyRejected(err.to_string()),
                    PasskeyFailure::Internal(err) => AuthError::Internal(err),
                });
            }
        };
        self.limiter.success(&key);
        let detail =
            device.as_deref().map_or_else(|| "passkey, browser".to_owned(), |d| format!("passkey, device {d}"));
        self.store.audit(AuditEvent::SignIn, Some(user.id), Some(&user.username), Some(&client.ip), &detail);
        self.issue(user, device, client)
    }

    /// The user whose stored passkey made the sign-in answer.
    fn check_passkey(&self, passkeys: &Passkeys, req: &PasskeySignInRequest) -> Result<User, PasskeyFailure> {
        let (answer, user_handle, credential_id) = match passkeys.identify(req.credential.clone()) {
            Ok(found) => found,
            Err(err) => {
                passkeys.forget(&req.ceremony);
                return Err(err.into());
            }
        };
        let stored = self.store.find_passkey(&credential_id)?;
        let Some(stored) = stored.filter(|s| s.webauthn_id == user_handle.as_bytes()) else {
            passkeys.forget(&req.ceremony);
            return Err(CeremonyError::Rejected.into());
        };
        let mut passkey: Passkey = serde_json::from_str(&stored.credential).map_err(anyhow::Error::from)?;
        let changed = passkeys.finish_sign_in(&req.ceremony, &answer, &mut passkey)?;
        let updated = changed.then(|| serde_json::to_string(&passkey)).transpose().map_err(anyhow::Error::from)?;
        self.store.passkey_used(stored.id, updated.as_deref())?;
        Ok(stored.user)
    }

    /// Starts registering a passkey for the signed-in user.
    pub fn start_passkey_registration(&self, principal: &Principal) -> Result<PasskeyChallenge, AuthError> {
        let passkeys = self.relying_party()?;
        let user = &principal.user;
        let handle = Uuid::from_slice(&self.store.webauthn_id(user.id)?).map_err(anyhow::Error::from)?;
        let existing = self.store.passkey_credential_ids(user.id)?;
        Ok(passkeys.start_registration(handle, &user.username, principal.credential, existing)?.into())
    }

    /// Finishes registering a passkey, started by the same browser or device.
    pub fn register_passkey(
        &self,
        principal: &Principal,
        req: RegisterPasskeyRequest,
        client: &Client,
    ) -> Result<redshell_protocol::Passkey, AuthError> {
        let passkeys = self.relying_party()?;
        let name = match req.name.as_deref() {
            Some(name) => passkey_name(name)?,
            None => user_agent::describe(client.user_agent.as_deref()),
        };
        let passkey = passkeys
            .finish_registration(&req.ceremony, principal.credential, req.credential)
            .map_err(|err| AuthError::BadRequest(err.to_string()))?;
        let credential = serde_json::to_string(&passkey).map_err(anyhow::Error::from)?;
        let user = &principal.user;
        let added = self
            .store
            .add_passkey(user.id, passkey.cred_id().as_ref(), &name, &credential)?
            .ok_or_else(|| AuthError::Conflict("this passkey is registered already".into()))?;
        self.store.audit(AuditEvent::PasskeyAdded, Some(user.id), Some(&user.username), Some(&client.ip), &name);
        Ok(added)
    }

    pub fn rename_passkey(
        &self,
        principal: &Principal,
        id: i64,
        name: &str,
    ) -> Result<redshell_protocol::Passkey, AuthError> {
        let name = passkey_name(name)?;
        self.store
            .rename_passkey(principal.user.id, id, &name)?
            .ok_or_else(|| AuthError::NotFound("no such passkey".into()))
    }

    /// Revokes a passkey. The last one of a passkey-only user is refused:
    /// they would be locked out (turn passkey-only off first).
    pub fn revoke_passkey(&self, principal: &Principal, id: i64, client: &Client) -> Result<(), AuthError> {
        let user = &principal.user;
        match self.store.remove_passkey(user.id, id)? {
            Removal::Done => {
                let detail = format!("passkey {id}");
                self.store.audit(
                    AuditEvent::PasskeyRemoved,
                    Some(user.id),
                    Some(&user.username),
                    Some(&client.ip),
                    &detail,
                );
                Ok(())
            }
            Removal::NotFound => Err(AuthError::NotFound("no such passkey".into())),
            Removal::LastOfPasskeyOnly => Err(AuthError::Conflict(
                "this is your last passkey and you sign in with passkeys only: turn that off first".into(),
            )),
        }
    }

    /// Turns passkey-only sign-in on (needs a passkey) or off.
    pub fn set_passkey_only(&self, principal: &Principal, on: bool, client: &Client) -> Result<(), AuthError> {
        let user = &principal.user;
        if !self.store.set_passkey_only(user.id, on)? {
            return Err(AuthError::Conflict("add a passkey before turning password sign-in off".into()));
        }
        let detail = if on { "on" } else { "off" };
        self.store.audit(AuditEvent::PasskeyOnly, Some(user.id), Some(&user.username), Some(&client.ip), detail);
        Ok(())
    }
}

/// Why a passkey sign-in failed.
#[derive(Debug, thiserror::Error)]
enum PasskeyFailure {
    #[error(transparent)]
    Ceremony(#[from] CeremonyError),
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

impl From<Challenge> for PasskeyChallenge {
    fn from(challenge: Challenge) -> Self {
        Self { ceremony: challenge.ceremony, options: challenge.options }
    }
}

/// A passkey's name, trimmed: 1 to 64 characters.
fn passkey_name(name: &str) -> Result<String, AuthError> {
    let name = name.trim();
    if (1..=64).contains(&name.chars().count()) && !name.chars().any(char::is_control) {
        Ok(name.to_owned())
    } else {
        Err(AuthError::BadRequest("a passkey's name has 1 to 64 characters".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strangers_hold_few_ceremonies_and_never_registrations() {
        let ceremonies = Ceremonies::new(2, 3);
        let first = ceremonies.insert("a".into(), 1).unwrap();
        let second = ceremonies.insert("a".into(), 2).unwrap();
        ceremonies.insert("a".into(), 3).unwrap();
        assert!(ceremonies.take(&first).is_none(), "the starter's oldest made room");
        ceremonies.insert("b".into(), 4).unwrap();
        assert!(ceremonies.insert("c".into(), 5).is_none(), "full of others' ceremonies");
        assert_eq!(ceremonies.take(&second), Some((2, "a".into())));
        assert!(ceremonies.take(&second).is_none(), "used once");

        let passkeys = Passkeys::new(Some("https://box.example")).unwrap();
        let me = Credential::Browser(1);
        let registration = passkeys.start_registration(Uuid::new_v4(), "me", me, Vec::new()).unwrap();
        for _ in 0..600 {
            let _ = passkeys.start_sign_in("10.0.0.9");
        }
        let err = passkeys.finish_registration(&registration.ceremony, me, Value::Null).unwrap_err();
        assert!(matches!(err, CeremonyError::Malformed), "a flood of sign-ins left the registration alone");
    }

    #[test]
    fn only_secure_origins_with_a_name() {
        assert!(Passkeys::new(Some("https://box.tailnet.ts.net")).is_ok());
        assert!(Passkeys::new(Some("http://localhost:4747")).is_ok());
        for refused in [None, Some("http://box.lan"), Some("https://10.0.0.2"), Some("http://127.0.0.1:4747")] {
            let err = Passkeys::new(refused).err().unwrap();
            assert!(err.contains("server.public_url"), "{refused:?}: {err}");
        }
    }

    #[test]
    fn registration_asks_for_a_discoverable_passkey_and_ceremonies_are_single_use() {
        let passkeys = Passkeys::new(Some("https://box.example")).unwrap();
        let me = Credential::Browser(1);
        let challenge = passkeys.start_registration(Uuid::new_v4(), "me", me, Vec::new()).unwrap();
        let selection = &challenge.options["publicKey"]["authenticatorSelection"];
        assert_eq!(selection["residentKey"], "required");
        assert_eq!(challenge.options["publicKey"]["rp"]["id"], "box.example");

        let other = Credential::Browser(2);
        let err = passkeys.finish_registration(&challenge.ceremony, other, Value::Null).unwrap_err();
        assert!(matches!(err, CeremonyError::Unknown), "bound to the browser that started it");
        let err = passkeys.finish_registration(&challenge.ceremony, me, Value::Null).unwrap_err();
        assert!(matches!(err, CeremonyError::Unknown), "the failed attempt used it up");

        let sign_in = passkeys.start_sign_in("10.0.0.1").unwrap();
        assert!(sign_in.options.get("mediation").is_none());
        assert_eq!(sign_in.options["publicKey"]["userVerification"], "required");
    }
}
