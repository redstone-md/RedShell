//! Desktop pairing: a device asks for a sign-in, a signed-in browser
//! approves it by typing the short code the device shows.
//!
//! 1. The device opens a request ([`Auth::start_pairing`]) and shows its
//!    code (`KX7-4MP`); it keeps the request id and a poll secret.
//! 2. A signed-in user types the code, sees the device's name and system
//!    and where the request came from, and approves or rejects it. The code
//!    only ever arrives as typed by the user, never from a link, so a
//!    request someone else started cannot be approved by clicking.
//! 3. The device polls with its secret ([`Auth::poll_pairing`]) and, once
//!    approved, collects its token a single time; the token is made then,
//!    so none waits in memory, and only while the sign-in that approved it
//!    still holds.
//!
//! Requests live in memory for [`PAIRING_TTL`]. At most [`MAX_PENDING`]
//! wait at once, and [`MAX_PER_ADDRESS`] from one address: past either, a
//! new request pushes out the oldest unanswered one (of that address, or
//! of anyone), so nobody can fill the list for everyone. Starting, polling
//! and typing codes are rate-limited.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use rand_core::{OsRng, RngCore as _};
use redshell_protocol::{PairStarted, PairStatus, PairingInfo, User};

use super::{Auth, AuthError, Client, Issued, Principal, Proof, address_key, device_name, secret};
use crate::now_ms;
use crate::store::{AuditEvent, Credential, SignInMethod};

/// How long a pairing request can be approved and collected.
pub const PAIRING_TTL: Duration = Duration::from_secs(10 * 60);
/// Requests waiting at once, from everyone.
const MAX_PENDING: usize = 64;
/// Requests waiting at once from one address (an IPv6 /64).
const MAX_PER_ADDRESS: usize = 4;
/// Letters and digits of a code: no `0 O 1 I L`, which read alike.
const ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
/// Characters in a code, without the dash.
const CODE_LEN: usize = 6;

/// Where a request is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Stage {
    Pending,
    /// Approved; the device has not collected its token yet.
    Approved(Approver),
    Rejected,
}

/// Who approved a request: the user, and the sign-in they approved it with.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Approver {
    user: User,
    credential: Credential,
    token_hash: [u8; 32],
    /// What the approving sign-in was made with; the device counts as made
    /// with it too.
    signed_in_with: SignInMethod,
}

impl From<&Principal> for Approver {
    fn from(principal: &Principal) -> Self {
        Self {
            user: principal.user.clone(),
            credential: principal.credential,
            token_hash: principal.token_hash,
            signed_in_with: principal.signed_in_with,
        }
    }
}

struct Request {
    code: String,
    poll_hash: [u8; 32],
    device_name: String,
    platform: Option<String>,
    ip: String,
    /// What the request counts against: [`address_key`] of `ip`.
    address: String,
    created_at: i64,
    expires: Instant,
    stage: Stage,
}

impl Request {
    fn info(&self) -> PairingInfo {
        PairingInfo {
            code: display(&self.code),
            device_name: self.device_name.clone(),
            platform: self.platform.clone(),
            ip: self.ip.clone(),
            same_address: false,
            created_at: self.created_at,
            expires_at: self.created_at + PAIRING_TTL.as_millis() as i64,
        }
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
enum PairingError {
    #[error("too many pairing requests are waiting; try again in a few minutes")]
    Full,
    #[error("no pairing request has that code, or it expired")]
    UnknownCode,
    #[error("that pairing request was answered already")]
    Answered,
}

impl From<PairingError> for AuthError {
    fn from(err: PairingError) -> Self {
        match err {
            PairingError::Full => AuthError::RateLimited(Duration::from_secs(60)),
            PairingError::UnknownCode => AuthError::NotFound(err.to_string()),
            PairingError::Answered => AuthError::Conflict(err.to_string()),
        }
    }
}

/// The pairing requests in flight.
#[derive(Default)]
pub struct Pairings {
    requests: Mutex<HashMap<String, Request>>,
}

impl Pairings {
    /// Opens a request; its id, code and poll secret.
    fn start(&self, device_name: String, platform: Option<String>, ip: String) -> Result<PairStarted, PairingError> {
        let mut requests = self.requests.lock();
        let now = Instant::now();
        requests.retain(|_, r| r.expires > now);
        let address = address_key(&ip);
        let oldest_pending = |requests: &HashMap<String, Request>, address: Option<&str>| {
            let pending =
                requests.iter().filter(|(_, r)| r.stage == Stage::Pending && address.is_none_or(|a| r.address == a));
            pending.min_by_key(|(_, r)| r.expires).map(|(id, _)| id.clone())
        };
        if requests.values().filter(|r| r.address == address).count() >= MAX_PER_ADDRESS
            && let Some(id) = oldest_pending(&requests, Some(&address))
        {
            requests.remove(&id);
        }
        if requests.len() >= MAX_PENDING {
            let id = oldest_pending(&requests, None).ok_or(PairingError::Full)?;
            requests.remove(&id);
        }
        let code = loop {
            let code = new_code();
            if !requests.values().any(|r| r.code == code) {
                break code;
            }
        };
        let (id, poll_secret) = (secret::random_string(16), secret::new_token());
        let request = Request {
            code,
            poll_hash: secret::token_hash(&poll_secret),
            device_name,
            platform,
            ip,
            address,
            created_at: now_ms(),
            expires: now + PAIRING_TTL,
            stage: Stage::Pending,
        };
        let info = request.info();
        requests.insert(id.clone(), request);
        Ok(PairStarted { id, code: info.code, poll_secret, expires_at: info.expires_at, url: String::new() })
    }

    /// The pending request with `code`, as typed (any case, dashes and
    /// spaces ignored); with `answer`, approved by that approver or rejected.
    fn find(&self, code: &str, answer: Option<Option<Approver>>) -> Result<PairingInfo, PairingError> {
        let code = normalize(code);
        let now = Instant::now();
        let mut requests = self.requests.lock();
        let request =
            requests.values_mut().find(|r| r.code == code && r.expires > now).ok_or(PairingError::UnknownCode)?;
        if request.stage != Stage::Pending {
            return Err(PairingError::Answered);
        }
        if let Some(approver) = answer {
            request.stage = approver.map_or(Stage::Rejected, Stage::Approved);
        }
        Ok(request.info())
    }

    /// Drops the requests `user_id` approved that wait for their device.
    pub(super) fn forget_approved_by(&self, user_id: i64) {
        self.requests.lock().retain(|_, r| !matches!(&r.stage, Stage::Approved(a) if a.user.id == user_id));
    }

    /// Where request `id` is, for the holder of `poll_secret`; `None` for
    /// an unknown or expired request and a wrong secret alike. An answered
    /// request is handed out once and then forgotten, with the device's
    /// name.
    fn poll(&self, id: &str, poll_secret: &str) -> Option<(Stage, String)> {
        let mut requests = self.requests.lock();
        let request = requests.get(id).filter(|r| r.expires > Instant::now())?;
        if request.poll_hash != secret::token_hash(poll_secret) {
            return None;
        }
        let answer = (request.stage.clone(), request.device_name.clone());
        if answer.0 != Stage::Pending {
            requests.remove(id);
        }
        Some(answer)
    }
}

impl Auth {
    /// A device asks to be paired.
    pub fn start_pairing(
        &self,
        device: &str,
        platform: Option<&str>,
        client: &Client,
    ) -> Result<PairStarted, AuthError> {
        let key = format!("pair:{}", address_key(&client.ip));
        self.limiter.check(&key, Instant::now()).map_err(AuthError::RateLimited)?;
        let device = device_name(device)?;
        let platform = platform.map(|p| p.trim().chars().take(40).collect::<String>()).filter(|p| !p.is_empty());
        // Each request counts against the address; a device that pairs clears it.
        self.limiter.failure(&key, Instant::now());
        let mut started = self.pairings.start(device.clone(), platform, client.ip.clone())?;
        started.url = format!("{}/pair", self.base_url);
        self.store.audit(AuditEvent::PairingRequested, None, None, Some(&client.ip), &device);
        Ok(started)
    }

    /// The device polls its request `id` with its secret.
    pub fn poll_pairing(&self, id: &str, poll_secret: &str, client: &Client) -> Result<PairStatus, AuthError> {
        let key = format!("pair-poll:{}", address_key(&client.ip));
        self.limiter.check(&key, Instant::now()).map_err(AuthError::RateLimited)?;
        let Some((stage, device)) = self.pairings.poll(id, poll_secret) else {
            self.limiter.failure(&key, Instant::now());
            return Err(AuthError::NotFound("no such pairing request, or it expired".into()));
        };
        // Failures expire with time only: a valid poll of one's own request must not reset the
        // backoff on guessing other requests' ids and secrets.
        match stage {
            Stage::Pending => Ok(PairStatus::Pending),
            Stage::Rejected => Ok(PairStatus::Rejected),
            Stage::Approved(approver) => {
                let Approver { user, credential, token_hash, signed_in_with } = approver;
                if !self.store.credential_live(user.id, credential, &token_hash)? {
                    let detail = format!("device {device}: the approving sign-in ended");
                    let ip = Some(client.ip.as_str());
                    self.store.audit(AuditEvent::PairingRejected, Some(user.id), Some(&user.username), ip, &detail);
                    return Ok(PairStatus::Rejected);
                }
                let signed_in = self.issue(user, Some(device.clone()), client, Proof::Vouched(signed_in_with))?;
                let Issued::DeviceToken(device_token) = signed_in.issued else {
                    return Err(anyhow::anyhow!("pairing issued a cookie").into());
                };
                let user = signed_in.user;
                self.limiter.success(&format!("pair:{}", address_key(&client.ip)));
                let detail = format!("device {device}");
                self.store.audit(AuditEvent::Paired, Some(user.id), Some(&user.username), Some(&client.ip), &detail);
                Ok(PairStatus::Approved { user, device_token })
            }
        }
    }

    /// The pending request with the `code` the user typed, and whether it
    /// came from the user's address; with `answer`, approves (`true`) or
    /// rejects it.
    pub fn pairing_by_code(
        &self,
        principal: &Principal,
        code: &str,
        answer: Option<bool>,
        client: &Client,
    ) -> Result<PairingInfo, AuthError> {
        let user = &principal.user;
        let key = format!("pair-code:{}", user.id);
        self.user_limiter.check(&key, Instant::now()).map_err(AuthError::RateLimited)?;
        if answer == Some(true) {
            self.require_reauth(principal)?;
        }
        let decision = answer.map(|approve| approve.then(|| Approver::from(principal)));
        // Wrong codes slow the user down; a right one does not undo that, or one
        // known code would let them guess on.
        let info = self.pairings.find(code, decision).inspect_err(|err| {
            if *err == PairingError::UnknownCode {
                self.user_limiter.failure(&key, Instant::now());
            }
        })?;
        let info = PairingInfo { same_address: address_key(&info.ip) == address_key(&client.ip), ..info };
        if let Some(approve) = answer {
            let event = if approve { AuditEvent::PairingApproved } else { AuditEvent::PairingRejected };
            let place = if info.same_address { "this address" } else { "elsewhere" };
            let detail = format!("device {} from {} ({place})", info.device_name, info.ip);
            self.store.audit(event, Some(user.id), Some(&user.username), Some(&client.ip), &detail);
        }
        Ok(info)
    }
}

/// Whether a path segment is a pairing code (`KX7-4MP`, `kx74mp`) rather
/// than a request id.
pub fn is_code(text: &str) -> bool {
    let code = normalize(text);
    code.len() == CODE_LEN && code.bytes().all(|b| ALPHABET.contains(&b))
}

fn new_code() -> String {
    let mut bytes = [0u8; CODE_LEN];
    OsRng.fill_bytes(&mut bytes);
    // 256 is not a multiple of the alphabet's 31 letters; the bias is too small to matter.
    bytes.iter().map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char).collect()
}

/// `kx7 4mp` → `KX74MP`.
fn normalize(code: &str) -> String {
    code.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect()
}

/// `KX74MP` → `KX7-4MP`.
fn display(code: &str) -> String {
    format!("{}-{}", &code[..CODE_LEN / 2], &code[CODE_LEN / 2..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approver() -> Approver {
        let user = User { id: 1, username: "me".into(), created_at: 0 };
        Approver {
            user,
            credential: Credential::Browser(1),
            token_hash: [7; 32],
            signed_in_with: SignInMethod::Passkey,
        }
    }

    impl Pairings {
        fn expire_all(&self) {
            for request in self.requests.lock().values_mut() {
                request.expires = Instant::now();
            }
        }
    }

    #[test]
    fn approve_then_collect_once() {
        let pairings = Pairings::default();
        let started = pairings.start("laptop".into(), Some("Linux".into()), "10.0.0.2".into()).unwrap();
        assert!(is_code(&started.code) && started.code.as_bytes()[3] == b'-', "{}", started.code);
        assert!(!is_code(&started.id));
        assert_eq!(pairings.poll(&started.id, &started.poll_secret), Some((Stage::Pending, "laptop".into())));
        assert_eq!(pairings.poll(&started.id, "wrong"), None);

        let typed = started.code.to_lowercase().replace('-', " ");
        let info = pairings.find(&typed, None).unwrap();
        assert_eq!((info.device_name.as_str(), info.ip.as_str()), ("laptop", "10.0.0.2"));
        assert_eq!((info.code, info.platform.as_deref()), (started.code.clone(), Some("Linux")));
        pairings.find(&started.code, Some(Some(approver()))).unwrap();
        assert_eq!(pairings.find(&started.code, Some(None)), Err(PairingError::Answered));
        assert_eq!(
            pairings.poll(&started.id, &started.poll_secret),
            Some((Stage::Approved(approver()), "laptop".into()))
        );
        assert_eq!(pairings.poll(&started.id, &started.poll_secret), None, "collected once");
    }

    #[test]
    fn rejected_unknown_and_expired() {
        let pairings = Pairings::default();
        let started = pairings.start("laptop".into(), None, "ip".into()).unwrap();
        assert_eq!(pairings.find("AAA-AAA", None), Err(PairingError::UnknownCode));
        pairings.find(&started.code, Some(None)).unwrap();
        assert_eq!(pairings.poll(&started.id, &started.poll_secret), Some((Stage::Rejected, "laptop".into())));

        let late = pairings.start("other".into(), None, "ip".into()).unwrap();
        pairings.expire_all();
        assert_eq!(pairings.find(&late.code, None), Err(PairingError::UnknownCode));
        assert_eq!(pairings.poll(&late.id, &late.poll_secret), None);
    }

    #[test]
    fn the_approver_learns_whether_the_device_is_where_they_are() {
        let auth = Auth::new(
            std::sync::Arc::new(crate::store::Store::in_memory()),
            crate::bus::Bus::default(),
            "https://box.example".into(),
            None,
        );
        let at = |ip: &str| Client { ip: ip.into(), user_agent: None };
        let started = auth.start_pairing("desk", None, &at("2001:db8:0:1::5")).unwrap();
        let principal = Principal {
            user: approver().user,
            credential: Credential::Browser(1),
            label: "Safari".into(),
            renewed: false,
            seen_at: 0,
            token_hash: [0; 32],
            reauth_at: None,
            signed_in_with: SignInMethod::Password,
        };
        let same = |ip: &str| auth.pairing_by_code(&principal, &started.code, None, &at(ip)).unwrap().same_address;
        assert!(same("2001:db8:0:1::9"), "the same /64");
        assert!(!same("2001:db8:0:2::5"));
        assert!(!same("10.0.0.1"));
    }

    #[test]
    fn valid_polls_do_not_reset_the_backoff_on_guesses() {
        let auth = Auth::new(
            std::sync::Arc::new(crate::store::Store::in_memory()),
            crate::bus::Bus::default(),
            "https://box.example".into(),
            None,
        );
        let attacker = Client { ip: "10.0.0.66".into(), user_agent: None };
        let own = auth.start_pairing("mine", None, &attacker).unwrap();
        let mut limited = false;
        for _ in 0..4 {
            match auth.poll_pairing(&own.id, &own.poll_secret, &attacker) {
                Ok(PairStatus::Pending) => {}
                Err(AuthError::RateLimited(_)) => limited = true,
                other => panic!("{other:?}"),
            }
            match auth.poll_pairing("guessed-id", "guessed-secret", &attacker) {
                Err(AuthError::NotFound(_)) => {}
                Err(AuthError::RateLimited(_)) => limited = true,
                other => panic!("{other:?}"),
            }
        }
        assert!(limited, "interleaved valid polls kept the guesses free");
    }

    #[test]
    fn new_requests_push_out_the_oldest_waiting_ones() {
        let pairings = Pairings::default();
        let start = |ip: &str| pairings.start("d".into(), None, ip.into()).unwrap();
        let first = start("2001:db8::1");
        for _ in 1..MAX_PER_ADDRESS {
            start("2001:db8::2");
        }
        let mine = start("10.0.0.1");
        start("2001:db8::3");
        assert_eq!(pairings.find(&first.code, None), Err(PairingError::UnknownCode), "one /64 keeps four");
        assert!(pairings.find(&mine.code, None).is_ok(), "others' requests stay");

        let approved = start("10.0.0.2");
        pairings.find(&approved.code, Some(Some(approver()))).unwrap();
        for i in 0..2 * MAX_PENDING {
            start(&format!("10.1.{}.{}", i / 250, i % 250));
        }
        assert_eq!(pairings.requests.lock().len(), MAX_PENDING);
        assert!(pairings.find(&mine.code, None).is_err(), "pushed out by newer ones");
        let kept = pairings.requests.lock().contains_key(&approved.id);
        assert!(kept, "an approved request waits for its device");

        let mut requests = pairings.requests.lock();
        for request in requests.values_mut() {
            request.stage = Stage::Rejected;
        }
        drop(requests);
        assert_eq!(pairings.start("d".into(), None, "ip".into()).unwrap_err(), PairingError::Full);
    }
}
