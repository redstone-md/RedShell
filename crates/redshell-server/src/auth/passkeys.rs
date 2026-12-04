//! WebAuthn ceremonies for passkeys, on `webauthn-rs`.
//!
//! The relying party is `server.public_url`: its host is the RP ID and the
//! URL the only accepted origin. Passkeys need a secure context, so they
//! are off unless that URL is `https`, or `http://localhost` for
//! development.
//!
//! A ceremony lasts [`CEREMONY_TTL`] and is finished at most once.
//! Registration asks for a discoverable credential, so a sign-in needs no
//! name: the authenticator says whose passkey it is.
//!
//! Starting a sign-in needs no account, so it must cost the server nothing
//! that strangers could use up: its state goes to the client inside the
//! ceremony id, signed with a key the server makes at start (HMAC-SHA256)
//! and with its expiry, and only finished sign-ins are remembered, until
//! they expire, so none is finished twice. A registration's state stays on
//! the server under a random id, bound to the browser or device that
//! started it; each holds a few (its oldest goes first), and when all
//! places are taken the oldest of anyone's goes.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac as _};
use parking_lot::Mutex;
use rand_core::{OsRng, RngCore as _};
use redshell_protocol::{PasskeyChallenge, PasskeySignInRequest, RegisterPasskeyRequest, User};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;
use webauthn_rs::prelude::{
    AuthenticationResult, CredentialID, DiscoverableAuthentication, Passkey, PasskeyAuthentication,
    PasskeyRegistration, PublicKeyCredential, RegisterPublicKeyCredential, Url, Uuid, Webauthn, WebauthnBuilder,
};
use webauthn_rs_proto::ResidentKeyRequirement;

use super::{Auth, AuthError, Client, Principal, Proof, SignedIn, device_name, ip_key, secret, user_agent};
use crate::bus::BusEvent;
use crate::now_ms;
use crate::store::{AuditEvent, Credential, Removal, SignInMethod};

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

    /// Keeps `state` under a new id, making room by dropping the starter's
    /// oldest ceremony, or anyone's when every place is taken.
    fn insert(&self, starter: String, state: S) -> String {
        let now = Instant::now();
        let mut map = self.map.lock();
        map.retain(|_, c| c.expires > now);
        let oldest = |map: &HashMap<String, Ceremony<S>>, mine: bool| {
            let candidates = map.iter().filter(|(_, c)| !mine || c.starter == starter);
            candidates.min_by_key(|(_, c)| c.expires).map(|(id, _)| id.clone())
        };
        if map.values().filter(|c| c.starter == starter).count() >= self.per_starter
            && let Some(id) = oldest(&map, true)
        {
            map.remove(&id);
        }
        if map.len() >= self.total
            && let Some(id) = oldest(&map, false)
        {
            map.remove(&id);
        }
        let id = secret::new_token();
        map.insert(id.clone(), Ceremony { state, starter, expires: now + CEREMONY_TTL });
        id
    }

    /// The live ceremony `id` and who started it, removed: each is used once.
    fn take(&self, id: &str) -> Option<(S, String)> {
        let ceremony = self.map.lock().remove(id)?;
        (ceremony.expires > Instant::now()).then_some((ceremony.state, ceremony.starter))
    }
}

/// Sign-in ceremonies: signed state handed to the client, and those
/// finished, until they expire.
struct SignIns {
    key: [u8; 32],
    finished: Mutex<HashMap<[u8; 32], i64>>,
}

/// What a sign-in ceremony id carries, before its signature.
#[derive(Serialize, Deserialize)]
struct SignInState {
    state: DiscoverableAuthentication,
    /// Unix ms.
    expires_at: i64,
}

impl SignIns {
    fn new() -> Self {
        let mut key = [0u8; 32];
        OsRng.fill_bytes(&mut key);
        Self { key, finished: Mutex::default() }
    }

    fn mac(&self) -> Hmac<Sha256> {
        Hmac::new_from_slice(&self.key).expect("HMAC takes a key of any length")
    }

    /// The ceremony id for `state`: `<state>.<signature>`, base64url.
    fn seal(&self, state: DiscoverableAuthentication) -> serde_json::Result<String> {
        let expires_at = now_ms() + CEREMONY_TTL.as_millis() as i64;
        let body = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&SignInState { state, expires_at })?);
        let mut mac = self.mac();
        mac.update(body.as_bytes());
        Ok(format!("{body}.{}", URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())))
    }

    /// The state of a ceremony this server started that has not expired or
    /// been finished.
    fn open(&self, ceremony: &str) -> Result<DiscoverableAuthentication, CeremonyError> {
        let (body, signature) = ceremony.split_once('.').ok_or(CeremonyError::Unknown)?;
        let signature = URL_SAFE_NO_PAD.decode(signature).map_err(|_| CeremonyError::Unknown)?;
        let mut mac = self.mac();
        mac.update(body.as_bytes());
        mac.verify_slice(&signature).map_err(|_| CeremonyError::Unknown)?;
        let json = URL_SAFE_NO_PAD.decode(body).map_err(|_| CeremonyError::Unknown)?;
        let sealed: SignInState = serde_json::from_slice(&json).map_err(|_| CeremonyError::Unknown)?;
        let finished = self.finished.lock().contains_key(&secret::token_hash(ceremony));
        if sealed.expires_at <= now_ms() || finished {
            return Err(CeremonyError::Unknown);
        }
        Ok(sealed.state)
    }

    /// Records a ceremony as finished; `false` when it was already.
    fn finish(&self, ceremony: &str) -> bool {
        let now = now_ms();
        let mut finished = self.finished.lock();
        finished.retain(|_, expires| *expires > now);
        let expires = now + CEREMONY_TTL.as_millis() as i64;
        finished.insert(secret::token_hash(ceremony), expires).is_none()
    }
}

/// Why a ceremony did not complete.
#[derive(Debug, thiserror::Error)]
pub enum CeremonyError {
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
    /// Re-authentications, bound like registrations to who started them.
    reauths: Ceremonies<Box<PasskeyAuthentication>>,
    sign_ins: SignIns,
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
        Ok(Self {
            webauthn,
            registrations: Ceremonies::new(4, 256),
            reauths: Ceremonies::new(4, 256),
            sign_ins: SignIns::new(),
        })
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
    ) -> anyhow::Result<Challenge> {
        let exclude = (!existing.is_empty()).then_some(existing);
        let (mut options, state) = self.webauthn.start_passkey_registration(user, username, username, exclude)?;
        // Discoverable, so that signing in needs no name.
        if let Some(selection) = options.public_key.authenticator_selection.as_mut() {
            selection.resident_key = Some(ResidentKeyRequirement::Required);
            selection.require_resident_key = true;
        }
        let id = self.registrations.insert(starter(by), Box::new(state));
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

    /// Starts a re-authentication of `by` with one of `passkeys`, the
    /// user's own.
    pub fn start_reauth(&self, by: Credential, passkeys: &[Passkey]) -> anyhow::Result<Challenge> {
        let (options, state) = self.webauthn.start_passkey_authentication(passkeys)?;
        let id = self.reauths.insert(starter(by), Box::new(state));
        Ok(Challenge { ceremony: id, options: serde_json::to_value(options)? })
    }

    /// Checks the answer to a re-authentication `by` started.
    pub fn finish_reauth(
        &self,
        ceremony: &str,
        by: Credential,
        answer: Value,
    ) -> Result<AuthenticationResult, CeremonyError> {
        let state = match self.reauths.take(ceremony) {
            Some((state, started_by)) if started_by == starter(by) => state,
            _ => return Err(CeremonyError::Unknown),
        };
        let answer: PublicKeyCredential = serde_json::from_value(answer).map_err(|_| CeremonyError::Malformed)?;
        self.webauthn.finish_passkey_authentication(&answer, &state).map_err(|err| {
            log::info!("passkey re-authentication refused: {err}");
            CeremonyError::Rejected
        })
    }

    /// Starts a sign-in with any passkey of this server.
    pub fn start_sign_in(&self) -> anyhow::Result<Challenge> {
        let (mut options, state) = self.webauthn.start_discoverable_authentication()?;
        // webauthn-rs asks for conditional mediation (autofill); the sign-in button wants the
        // browser's dialog. A client that autofills sets `mediation` itself.
        options.mediation = None;
        Ok(Challenge { ceremony: self.sign_ins.seal(state)?, options: serde_json::to_value(options)? })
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
        let state = self.sign_ins.open(ceremony)?;
        let result = self.webauthn.finish_discoverable_authentication_v2(answer, state, &*passkey).map_err(|err| {
            log::info!("passkey sign-in refused: {err}");
            CeremonyError::Rejected
        })?;
        if !self.sign_ins.finish(ceremony) {
            return Err(CeremonyError::Unknown);
        }
        Ok(passkey.update_credential(&result) == Some(true))
    }
}

/// Who started a registration, as ceremonies record it.
fn starter(credential: Credential) -> String {
    format!("{credential:?}")
}

impl Auth {
    /// The relying party, or why passkeys are off on this server.
    pub(super) fn relying_party(&self) -> Result<&Passkeys, AuthError> {
        self.passkeys.as_ref().map_err(|why| AuthError::Unavailable(why.clone()))
    }

    pub fn passkeys_available(&self) -> bool {
        self.passkeys.is_ok()
    }

    /// Starts a sign-in with any passkey. Open to everyone and free: the
    /// backoff applies when the answer comes.
    pub fn start_passkey_sign_in(&self) -> Result<PasskeyChallenge, AuthError> {
        Ok(self.relying_party()?.start_sign_in()?.into())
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
        self.issue(user, device, client, Proof::Own(SignInMethod::Passkey))
    }

    /// The user whose stored passkey made the sign-in answer.
    fn check_passkey(&self, passkeys: &Passkeys, req: &PasskeySignInRequest) -> Result<User, PasskeyFailure> {
        let (answer, user_handle, credential_id) = passkeys.identify(req.credential.clone())?;
        let stored = self.store.find_passkey(&credential_id)?;
        let Some(stored) = stored.filter(|s| s.webauthn_id == user_handle.as_bytes()) else {
            return Err(CeremonyError::Rejected.into());
        };
        let mut passkey: Passkey = serde_json::from_str(&stored.credential).map_err(anyhow::Error::from)?;
        let changed = passkeys.finish_sign_in(&req.ceremony, &answer, &mut passkey)?;
        let updated = changed.then(|| serde_json::to_string(&passkey)).transpose().map_err(anyhow::Error::from)?;
        self.store.passkey_used(stored.id, updated.as_deref())?;
        Ok(stored.user)
    }

    /// Starts registering a passkey for the signed-in user, who
    /// re-authenticated recently.
    pub fn start_passkey_registration(&self, principal: &Principal) -> Result<PasskeyChallenge, AuthError> {
        let passkeys = self.relying_party()?;
        self.require_reauth(principal)?;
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
        self.require_reauth(principal)?;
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

    /// Turns passkey-only sign-in on (needs a passkey) or off. Turning it
    /// on ends the user's other sign-ins made with the password, devices
    /// paired from one included: the password no longer gets anyone in.
    pub fn set_passkey_only(&self, principal: &Principal, on: bool, client: &Client) -> Result<(), AuthError> {
        self.require_reauth(principal)?;
        let user = &principal.user;
        if !self.store.set_passkey_only(user.id, on)? {
            return Err(AuthError::Conflict("add a passkey before turning password sign-in off".into()));
        }
        let detail = match on {
            true => {
                let ended = self.store.revoke_password_sign_ins(user.id, principal.credential)?;
                for credential in &ended {
                    self.bus.send(BusEvent::Revoked(*credential));
                }
                format!("on; {} password sign-in(s) ended", ended.len())
            }
            false => "off".to_owned(),
        };
        self.store.audit(AuditEvent::PasskeyOnly, Some(user.id), Some(&user.username), Some(&client.ip), &detail);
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
    fn full_ceremonies_make_room_and_sign_ins_store_nothing() {
        let ceremonies = Ceremonies::new(2, 3);
        let first = ceremonies.insert("a".into(), 1);
        let second = ceremonies.insert("a".into(), 2);
        ceremonies.insert("a".into(), 3);
        assert!(ceremonies.take(&first).is_none(), "the starter's oldest made room");
        ceremonies.insert("b".into(), 4);
        ceremonies.insert("c".into(), 5);
        assert!(ceremonies.take(&second).is_none(), "full: the oldest of anyone's made room");
        assert_eq!(ceremonies.map.lock().len(), 3);

        let passkeys = Passkeys::new(Some("https://box.example")).unwrap();
        let me = Credential::Browser(1);
        let registration = passkeys.start_registration(Uuid::new_v4(), "me", me, Vec::new()).unwrap();
        for _ in 0..600 {
            passkeys.start_sign_in().unwrap();
        }
        assert!(passkeys.sign_ins.finished.lock().is_empty());
        let err = passkeys.finish_registration(&registration.ceremony, me, Value::Null).unwrap_err();
        assert!(matches!(err, CeremonyError::Malformed), "a flood of sign-ins left the registration alone");
    }

    #[test]
    fn sign_in_ceremonies_are_signed_expire_and_finish_once() {
        let passkeys = Passkeys::new(Some("https://box.example")).unwrap();
        let ceremony = passkeys.start_sign_in().unwrap().ceremony;
        assert!(passkeys.sign_ins.open(&ceremony).is_ok());
        let (body, signature) = ceremony.split_once('.').unwrap();
        let mut forged = URL_SAFE_NO_PAD.decode(body).unwrap();
        forged[10] ^= 1;
        let forged = format!("{}.{signature}", URL_SAFE_NO_PAD.encode(forged));
        assert!(passkeys.sign_ins.open(&forged).is_err(), "changed state");
        let elsewhere = Passkeys::new(Some("https://box.example")).unwrap();
        assert!(elsewhere.sign_ins.open(&ceremony).is_err(), "another server's (or run's) key");

        let state = passkeys.sign_ins.open(&ceremony).unwrap();
        let expired = SignInState { state, expires_at: now_ms() - 1 };
        let body = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&expired).unwrap());
        let mut mac = passkeys.sign_ins.mac();
        mac.update(body.as_bytes());
        let expired = format!("{body}.{}", URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()));
        assert!(passkeys.sign_ins.open(&expired).is_err(), "expired");

        assert!(passkeys.sign_ins.finish(&ceremony));
        assert!(passkeys.sign_ins.open(&ceremony).is_err(), "finished");
        assert!(!passkeys.sign_ins.finish(&ceremony));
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

        let sign_in = passkeys.start_sign_in().unwrap();
        assert!(sign_in.options.get("mediation").is_none());
        assert_eq!(sign_in.options["publicKey"]["userVerification"], "required");
    }
}
