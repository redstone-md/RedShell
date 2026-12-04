//! Who is signed in: first-run setup, password sign-in with backoff,
//! browser sessions and device tokens.

mod limiter;
mod pairing;
mod passkeys;
pub mod password;
mod queue;
mod reauth;
pub mod secret;
mod user_agent;

use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use redshell_protocol::{ChangePasswordRequest, SetupRequest, SignInRequest, User};

use crate::bus::{Bus, BusEvent};
use crate::now_ms;
use crate::store::{AuditEvent, Credential, SignInMethod, Store};
use limiter::Limiter;
use pairing::Pairings;
pub use pairing::is_code as is_pairing_code;
use passkeys::Passkeys;
use queue::PasswordQueue;

/// Name of the browser session cookie. The `__Host-` prefix makes browsers
/// accept it only when Secure, for this host and path `/`.
pub const COOKIE: &str = "__Host-redshell-session";
/// A browser session lasts this long after it was last used.
pub const SESSION_TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// Use of a credential is written back, and a browser session's expiry
/// pushed out, at most this often.
const TOUCH_EVERY_MS: i64 = 60 * 60 * 1000;
/// How long a setup link works.
const SETUP_TTL: Duration = Duration::from_secs(30 * 60);
/// Longest user name, also for a sign-in: a longer one is refused before
/// it reaches the log, the backoff or the audit log.
const MAX_USERNAME: usize = 64;
/// Throttled sign-ins are logged at most this often.
const THROTTLE_LOG_EVERY: Duration = Duration::from_secs(60);
/// Password checks that may wait in each queue.
const MAX_WAITING_CHECKS: usize = 16;
/// Longest backoff a client address earns.
const MAX_ADDRESS_DELAY: Duration = Duration::from_secs(15 * 60);
/// Longest backoff a user name earns. Anyone who knows the name can earn
/// it, locking its owner out too; kept short so that costs little, while
/// guesses from many addresses still meet it.
const MAX_USER_DELAY: Duration = Duration::from_secs(2 * 60);

/// A signed-in request's user and credential.
#[derive(Debug, Clone)]
pub struct Principal {
    pub user: User,
    pub credential: Credential,
    /// The device's or browser's name (`Safari on iPhone`): who answered an
    /// approval.
    pub label: String,
    /// The browser session's expiry was pushed out: send the cookie again.
    pub renewed: bool,
    /// When the credential's use was last recorded.
    pub seen_at: i64,
    /// SHA-256 of the token: what tells this credential from a later one
    /// with the same id.
    pub token_hash: [u8; 32],
    /// When it last proved who it is (see `reauth`).
    pub reauth_at: Option<i64>,
    pub signed_in_with: SignInMethod,
}

/// How a new sign-in proved who it is.
#[derive(Debug, Clone, Copy)]
enum Proof {
    /// It authenticated itself: a fresh re-authentication too.
    Own(SignInMethod),
    /// A signed-in user approved it (pairing); they had signed in this way.
    Vouched(SignInMethod),
}

impl Principal {
    /// Whether this sign-in still holds (not revoked, not expired).
    pub fn still_valid(&self, store: &Store) -> anyhow::Result<bool> {
        store.credential_live(self.user.id, self.credential, &self.token_hash)
    }
}

/// A credential handed out by sign-in or setup.
#[derive(Debug, Clone)]
pub enum Issued {
    /// Goes into the session cookie.
    Cookie(String),
    /// Returned once to the device.
    DeviceToken(String),
}

pub struct SignedIn {
    pub user: User,
    pub issued: Issued,
}

/// Where a request comes from, for throttling and the audit log.
#[derive(Debug, Clone)]
pub struct Client {
    pub ip: String,
    pub user_agent: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("wrong username or password")]
    InvalidCredentials,
    #[error("too many failed attempts; try again in {} s", .0.as_secs().max(1))]
    RateLimited(Duration),
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    NotFound(String),
    #[error("this account signs in with a passkey only")]
    PasskeyRequired,
    #[error("confirm it's you first, with your password or a passkey")]
    ReauthRequired,
    #[error("{0}")]
    PasskeyRejected(String),
    /// A feature this server's configuration does not offer.
    #[error("{0}")]
    Unavailable(String),
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

struct SetupCode {
    code: String,
    expires: Instant,
}

pub struct Auth {
    store: Arc<Store>,
    bus: Bus,
    /// Backoff per client address (`ip:`, `pair:`, `pair-poll:` keys).
    limiter: Limiter,
    /// Backoff per user (`user:` and `pair-code:` keys).
    user_limiter: Limiter,
    setup: Mutex<Option<SetupCode>>,
    /// Where setup links point.
    base_url: String,
    /// Password checks of sign-ins and setup, which anyone can ask for.
    open_checks: PasswordQueue,
    /// Password checks of signed-in users, apart so that strangers cannot
    /// keep them waiting.
    account_checks: PasswordQueue,
    pairings: Pairings,
    /// The WebAuthn relying party, or why passkeys are off.
    passkeys: Result<Passkeys, String>,
    throttle_log: ThrottleLog,
}

/// Logs throttled sign-ins at most once every [`THROTTLE_LOG_EVERY`], with
/// how many went unlogged in between: they are free to make, so a flood of
/// them must not flood the log.
#[derive(Default)]
struct ThrottleLog(Mutex<(Option<Instant>, u64)>);

impl ThrottleLog {
    fn throttled(&self, username: &str, ip: &str, key: &str) {
        let mut state = self.0.lock();
        let (last, unlogged) = &mut *state;
        let now = Instant::now();
        if last.is_some_and(|at| now.duration_since(at) < THROTTLE_LOG_EVERY) {
            *unlogged += 1;
            return;
        }
        let more = match std::mem::take(unlogged) {
            0 => String::new(),
            n => format!(", and {n} more since the last report"),
        };
        *last = Some(now);
        log::warn!("sign-in as {username:?} from {ip} throttled ({key}){more}");
    }
}

impl Auth {
    /// `base_url` is where links point; passkeys need `public_origin`.
    pub fn new(store: Arc<Store>, bus: Bus, base_url: String, public_origin: Option<&str>) -> Self {
        Self {
            store,
            bus,
            limiter: Limiter::new(MAX_ADDRESS_DELAY),
            user_limiter: Limiter::new(MAX_USER_DELAY),
            setup: Mutex::new(None),
            base_url,
            open_checks: PasswordQueue::new(MAX_WAITING_CHECKS),
            account_checks: PasswordQueue::new(MAX_WAITING_CHECKS),
            pairings: Pairings::default(),
            passkeys: Passkeys::new(public_origin),
            throttle_log: ThrottleLog::default(),
        }
    }

    pub fn setup_required(&self) -> anyhow::Result<bool> {
        Ok(self.store.user_count()? == 0)
    }

    /// While no account exists, makes sure a setup code is valid (a new one
    /// when the last expired) and logs its link. Returns the link.
    pub fn announce_setup(&self) -> anyhow::Result<Option<String>> {
        if !self.setup_required()? {
            *self.setup.lock() = None;
            return Ok(None);
        }
        let mut setup = self.setup.lock();
        let now = Instant::now();
        let fresh = setup.as_ref().is_none_or(|s| s.expires <= now);
        if fresh {
            *setup = Some(SetupCode { code: secret::random_string(16), expires: now + SETUP_TTL });
        }
        let link =
            format!("{}/setup?code={}", self.base_url, setup.as_ref().map(|s| s.code.as_str()).unwrap_or_default());
        if fresh {
            log::warn!("No account exists yet. Create the first one within 30 minutes at:\n\n    {link}\n");
        }
        Ok(Some(link))
    }

    /// Creates the first account with the code from the setup link.
    pub async fn setup(&self, req: SetupRequest, client: &Client) -> Result<SignedIn, AuthError> {
        let _turn = self.open_checks.enter().await?;
        let ip_key = ip_key(client);
        self.limiter.check(&ip_key, Instant::now()).map_err(AuthError::RateLimited)?;
        let valid = self
            .setup
            .lock()
            .as_ref()
            .is_some_and(|s| s.expires > Instant::now() && secret::same_secret(&s.code, &req.code));
        if !valid {
            self.limiter.failure(&ip_key, Instant::now());
            return Err(AuthError::Forbidden(
                "the setup link is not valid; open the newest one in the server log".into(),
            ));
        }
        if !self.setup_required()? {
            return Err(AuthError::Conflict("setup is already done".into()));
        }
        check_username(&req.username)?;
        password::check_new(&req.password).map_err(AuthError::BadRequest)?;
        let hash = password::hash(req.password).await?;
        let user = self
            .store
            .create_user(&req.username, &hash)?
            .ok_or_else(|| AuthError::Conflict("that name is taken".into()))?;
        *self.setup.lock() = None;
        self.store.audit(AuditEvent::Setup, Some(user.id), Some(&user.username), Some(&client.ip), "");
        log::info!("created the first account, {}", user.username);
        self.issue(user, None, client, Proof::Own(SignInMethod::Password))
    }

    /// Password sign-in. Unknown users and wrong passwords fail alike, in
    /// time too; repeated failures are throttled per IP and per name.
    pub async fn sign_in(&self, req: SignInRequest, client: &Client) -> Result<SignedIn, AuthError> {
        if req.username.chars().count() > MAX_USERNAME {
            return Err(username_rule());
        }
        let _turn = self.open_checks.enter().await?;
        let now = Instant::now();
        let keys = [(&self.limiter, ip_key(client)), (&self.user_limiter, user_key(&req.username))];
        for (limiter, key) in &keys {
            if let Err(wait) = limiter.check(key, now) {
                // Logged (sparingly), not audited: throttled attempts are free to make.
                self.throttle_log.throttled(&req.username, &client.ip, key);
                return Err(AuthError::RateLimited(wait));
            }
        }
        let failed = || keys.iter().for_each(|(limiter, key)| limiter.failure(key, Instant::now()));
        let device = req.device_name.as_deref().map(device_name).transpose()?;
        let record = self.store.find_user(&req.username)?;
        let hash = record.as_ref().map(|r| r.password_hash.clone());
        if !password::verify(req.password, hash).await {
            failed();
            self.store.audit(AuditEvent::SignInFailed, None, Some(&req.username), Some(&client.ip), "");
            return Err(AuthError::InvalidCredentials);
        }
        let record = record.ok_or(AuthError::InvalidCredentials)?;
        if record.passkey_only {
            // Said only to someone who knows the password, so it tells strangers nothing. It
            // still counts as a failure, or answering it would let guesses go on unhindered.
            failed();
            let user = &record.user;
            let ip = Some(client.ip.as_str());
            self.store.audit(AuditEvent::SignInFailed, Some(user.id), Some(&user.username), ip, "passkey only");
            return Err(AuthError::PasskeyRequired);
        }
        keys.iter().for_each(|(limiter, key)| limiter.success(key));
        let user = record.user;
        let detail = device.as_deref().map_or_else(|| "browser".to_owned(), |d| format!("device {d}"));
        self.store.audit(AuditEvent::SignIn, Some(user.id), Some(&user.username), Some(&client.ip), &detail);
        self.issue(user, device, client, Proof::Own(SignInMethod::Password))
    }

    /// Makes a browser session, or a device token for `device`, recording
    /// its `proof`.
    fn issue(&self, user: User, device: Option<String>, client: &Client, proof: Proof) -> Result<SignedIn, AuthError> {
        let token = secret::new_token();
        let hash = secret::token_hash(&token);
        let (credential, issued) = match device {
            Some(name) => (self.store.create_device(user.id, &name, &hash, &client.ip)?, Issued::DeviceToken(token)),
            None => {
                let expires = now_ms() + SESSION_TTL.as_millis() as i64;
                let ua = client.user_agent.as_deref();
                let name = user_agent::describe(ua);
                (
                    self.store.create_browser_session(user.id, &hash, expires, &client.ip, ua, &name)?,
                    Issued::Cookie(token),
                )
            }
        };
        let (method, reauth_at) = match proof {
            Proof::Own(method) => (method, Some(now_ms())),
            Proof::Vouched(method) => (method, None),
        };
        self.store.issued(credential, method, reauth_at)?;
        Ok(SignedIn { user, issued })
    }

    /// The user behind a session cookie or a bearer device token. Use is
    /// recorded, and a browser session extended, at most hourly; the two
    /// are apart because an open WebSocket records use without a cookie
    /// to renew ([`Self::seen`]).
    pub fn authenticate(&self, cookie: Option<&str>, bearer: Option<&str>, client: &Client) -> Option<Principal> {
        let (device, token) = match (bearer, cookie) {
            (Some(token), _) => (true, token),
            (None, Some(token)) => (false, token),
            (None, None) => return None,
        };
        let token_hash = secret::token_hash(token);
        let owner = match self.store.find_token(device, &token_hash) {
            Ok(owner) => owner?,
            Err(err) => {
                log::error!("checking a token: {err:#}");
                return None;
            }
        };
        let now = now_ms();
        let ttl = SESSION_TTL.as_millis() as i64;
        let extend = owner.expires_at.filter(|expires| now + ttl - expires >= TOUCH_EVERY_MS).map(|_| now + ttl);
        let due = now - owner.last_seen_at >= TOUCH_EVERY_MS;
        let mut seen_at = owner.last_seen_at;
        if due || extend.is_some() {
            match self.store.touch(owner.credential, &client.ip, extend) {
                Ok(()) => seen_at = now,
                Err(err) => log::error!("recording a sign-in's use: {err:#}"),
            }
        }
        Some(Principal {
            user: owner.user,
            credential: owner.credential,
            label: owner.name,
            renewed: extend.is_some(),
            seen_at,
            token_hash,
            reauth_at: owner.reauth_at,
            signed_in_with: owner.signed_in_with,
        })
    }

    /// Records that `principal` is still in use (an open WebSocket), at
    /// most hourly. The expiry of a browser session stays: only a request
    /// that can renew the cookie pushes it out.
    pub fn seen(&self, principal: &mut Principal, client: &Client) {
        let now = now_ms();
        if now - principal.seen_at < TOUCH_EVERY_MS {
            return;
        }
        match self.store.touch(principal.credential, &client.ip, None) {
            Ok(()) => principal.seen_at = now,
            Err(err) => log::error!("recording a sign-in's use: {err:#}"),
        }
    }

    pub fn sign_out(&self, principal: &Principal, client: &Client) -> Result<(), AuthError> {
        self.revoke(principal, principal.credential, client).map(drop)
    }

    /// Revokes one of the principal's own credentials; `false` when it has
    /// no such credential. Another than its own needs a re-authentication.
    pub fn revoke(&self, principal: &Principal, credential: Credential, client: &Client) -> Result<bool, AuthError> {
        if credential != principal.credential {
            self.require_reauth(principal)?;
        }
        let user = &principal.user;
        if !self.store.revoke(user.id, credential)? {
            return Ok(false);
        }
        let (event, detail) = match credential == principal.credential {
            true => (AuditEvent::SignOut, String::new()),
            false => (AuditEvent::CredentialRevoked, format!("{credential:?}")),
        };
        self.store.audit(event, Some(user.id), Some(&user.username), Some(&client.ip), &detail);
        self.bus.send(BusEvent::Revoked(credential));
        Ok(true)
    }

    /// Changes the password after checking the current one (and, for a
    /// passkey-only account, a recent re-authentication), signs out every
    /// other browser and device, and drops pairings this user approved that
    /// wait for their device.
    pub async fn change_password(
        &self,
        principal: &Principal,
        req: ChangePasswordRequest,
        client: &Client,
    ) -> Result<(), AuthError> {
        let _turn = self.account_checks.enter().await?;
        let user = &principal.user;
        let key = user_key(&user.username);
        self.user_limiter.check(&key, Instant::now()).map_err(AuthError::RateLimited)?;
        password::check_new(&req.new_password).map_err(AuthError::BadRequest)?;
        let record = self.store.user_by_id(user.id)?.ok_or(AuthError::InvalidCredentials)?;
        if record.passkey_only {
            self.require_reauth(principal)?;
        }
        if !password::verify(req.current_password, Some(record.password_hash)).await {
            self.user_limiter.failure(&key, Instant::now());
            self.store.audit(
                AuditEvent::PasswordChangeFailed,
                Some(user.id),
                Some(&user.username),
                Some(&client.ip),
                "",
            );
            return Err(AuthError::InvalidCredentials);
        }
        let hash = password::hash(req.new_password).await?;
        self.store.set_password(user.id, &hash)?;
        self.store.revoke_all_except(user.id, Some(principal.credential))?;
        self.pairings.forget_approved_by(user.id);
        self.store.audit(AuditEvent::PasswordChanged, Some(user.id), Some(&user.username), Some(&client.ip), "");
        self.bus.send(BusEvent::RevokedAllBut { user_id: user.id, keep: principal.credential });
        Ok(())
    }

    #[cfg(test)]
    pub fn setup_code(&self) -> Option<String> {
        self.setup.lock().as_ref().map(|s| s.code.clone())
    }
}

/// The throttling key of a user name.
fn user_key(username: &str) -> String {
    format!("user:{}", username.to_lowercase())
}

/// The throttling key of a client address, shared by every way of signing in.
fn ip_key(client: &Client) -> String {
    format!("ip:{}", address_key(&client.ip))
}

/// What limits count a client address as: itself, or for IPv6 its /64,
/// which one home or machine usually has whole.
pub(crate) fn address_key(ip: &str) -> String {
    match ip.parse::<IpAddr>() {
        Ok(IpAddr::V6(v6)) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => {
                let s = v6.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
        },
        _ => ip.to_owned(),
    }
}

/// A device's name, trimmed: 1 to 100 characters, no control characters.
fn device_name(name: &str) -> Result<String, AuthError> {
    let name = name.trim();
    if (1..=100).contains(&name.chars().count()) && !name.chars().any(char::is_control) {
        Ok(name.to_owned())
    } else {
        Err(AuthError::BadRequest("a device name has 1 to 100 characters".into()))
    }
}

/// Names have 1 to [`MAX_USERNAME`] letters, digits and `. _ - @`.
fn check_username(name: &str) -> Result<(), AuthError> {
    let ok = (1..=MAX_USERNAME).contains(&name.chars().count())
        && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '@'));
    if ok { Ok(()) } else { Err(username_rule()) }
}

fn username_rule() -> AuthError {
    AuthError::BadRequest(format!("a name has 1 to {MAX_USERNAME} letters, digits, '.', '_', '-' or '@'"))
}

/// Validation shared with the `user` CLI.
pub fn valid_username(name: &str) -> Result<(), String> {
    check_username(name).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auth() -> Auth {
        Auth::new(Arc::new(Store::in_memory()), Bus::default(), "http://127.0.0.1:4747".into(), None)
    }

    fn client() -> Client {
        Client { ip: "10.0.0.1".into(), user_agent: Some("test".into()) }
    }

    #[tokio::test]
    async fn setup_then_sign_in_and_tokens() {
        let auth = auth();
        let link = auth.announce_setup().unwrap().unwrap();
        let code = auth.setup_code().unwrap();
        assert!(link.ends_with(&code));
        let bad = SetupRequest { code: "nope".into(), username: "me".into(), password: "long password".into() };
        assert!(matches!(auth.setup(bad, &client()).await, Err(AuthError::Forbidden(_))));
        let req = SetupRequest { code, username: "me".into(), password: "long password".into() };
        let done = auth.setup(req.clone(), &client()).await.unwrap();
        let Issued::Cookie(cookie) = done.issued else { panic!("setup signs the browser in") };
        assert!(auth.announce_setup().unwrap().is_none());
        assert!(matches!(auth.setup(req, &client()).await, Err(AuthError::Forbidden(_))), "the code is used up");

        let principal = auth.authenticate(Some(&cookie), None, &client()).unwrap();
        assert_eq!(principal.user.username, "me");
        let sign_in = |password: &str, device: Option<&str>| SignInRequest {
            username: "ME".into(),
            password: password.into(),
            device_name: device.map(Into::into),
        };
        let device = auth.sign_in(sign_in("long password", Some("laptop")), &client()).await.unwrap();
        let Issued::DeviceToken(token) = device.issued else { panic!("a named device gets a token") };
        assert!(auth.authenticate(None, Some(&token), &client()).is_some());
        assert!(auth.authenticate(None, Some(&cookie), &client()).is_none(), "a cookie is no bearer token");
        assert!(matches!(auth.sign_in(sign_in("wrong", None), &client()).await, Err(AuthError::InvalidCredentials)));

        auth.sign_out(&principal, &client()).unwrap();
        assert!(auth.authenticate(Some(&cookie), None, &client()).is_none());
    }

    #[tokio::test]
    async fn browsers_are_named_and_renewed_hourly() {
        let auth = auth();
        auth.store.create_user("me", &password::hash("long password".into()).await.unwrap()).unwrap();
        let iphone = Client {
            ip: "10.0.0.1".into(),
            user_agent: Some("Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) Version/18.1 Safari/604.1".into()),
        };
        let req = SignInRequest { username: "me".into(), password: "long password".into(), device_name: None };
        let Issued::Cookie(cookie) = auth.sign_in(req, &iphone).await.unwrap().issued else { panic!() };
        let mut principal = auth.authenticate(Some(&cookie), None, &iphone).unwrap();
        assert_eq!(principal.label, "Safari on iPhone");
        assert!(!principal.renewed, "a fresh session keeps its cookie");
        assert_eq!(auth.store.browser_sessions(principal.user.id).unwrap()[0].name, "Safari on iPhone");

        // An open WebSocket records use, without pushing out the expiry.
        principal.seen_at = 0;
        let elsewhere = Client { ip: "10.0.0.9".into(), user_agent: None };
        auth.seen(&mut principal, &elsewhere);
        assert!(principal.seen_at > 0);
        let session = &auth.store.browser_sessions(principal.user.id).unwrap()[0];
        assert_eq!(session.last_ip.as_deref(), Some("10.0.0.9"));
        // An expiry pushed out over an hour ago is pushed out again, with the cookie.
        let hours_ago = now_ms() + SESSION_TTL.as_millis() as i64 - 2 * TOUCH_EVERY_MS;
        auth.store.touch(principal.credential, "10.0.0.1", Some(hours_ago)).unwrap();
        assert!(auth.authenticate(Some(&cookie), None, &iphone).unwrap().renewed);
        assert!(!auth.authenticate(Some(&cookie), None, &iphone).unwrap().renewed);
    }

    #[tokio::test]
    async fn unknown_users_fail_like_wrong_passwords_and_get_throttled() {
        let auth = auth();
        auth.store.create_user("me", &password::hash("long password".into()).await.unwrap()).unwrap();
        let attempt = |name: &str| SignInRequest { username: name.into(), password: "guess".into(), device_name: None };
        for name in ["me", "ghost", "me"] {
            assert!(matches!(auth.sign_in(attempt(name), &client()).await, Err(AuthError::InvalidCredentials)));
        }
        assert!(matches!(auth.sign_in(attempt("other"), &client()).await, Err(AuthError::RateLimited(_))));
        let elsewhere = Client { ip: "10.0.0.2".into(), user_agent: None };
        assert!(matches!(auth.sign_in(attempt("ghost"), &elsewhere).await, Err(AuthError::InvalidCredentials)));
        let events = auth.store.audit_events();
        assert_eq!(events.iter().filter(|(e, _)| e == "sign_in_failed").count(), 4);
    }

    #[test]
    fn ipv6_clients_count_by_their_64() {
        assert_eq!(address_key("2001:db8:1:2:aaaa::1"), "2001:db8:1:2::/64");
        assert_eq!(address_key("2001:db8:1:2:bbbb::9"), "2001:db8:1:2::/64");
        assert_eq!(address_key("2001:db8:1:3::1"), "2001:db8:1:3::/64");
        assert_eq!(address_key("::ffff:10.0.0.1"), "10.0.0.1");
        assert_eq!(address_key("10.0.0.1"), "10.0.0.1");
    }

    #[tokio::test]
    async fn overlong_names_are_refused_before_anything_records_them() {
        let auth = auth();
        let req = SignInRequest { username: "x".repeat(65), password: "guess".into(), device_name: None };
        for _ in 0..5 {
            assert!(matches!(auth.sign_in(req.clone(), &client()).await, Err(AuthError::BadRequest(_))));
        }
        assert!(auth.store.audit_events().is_empty());
        let ok = SignInRequest { username: "x".repeat(64), ..req };
        assert!(matches!(auth.sign_in(ok, &client()).await, Err(AuthError::InvalidCredentials)), "not throttled");
    }

    #[tokio::test]
    async fn the_right_password_of_a_passkey_only_account_still_counts_as_a_failure() {
        let auth = auth();
        auth.store.create_user("me", &password::hash("long password".into()).await.unwrap()).unwrap();
        let user = auth.store.find_user("me").unwrap().unwrap().user;
        auth.store.add_passkey(user.id, b"cred", "key", "{}").unwrap();
        assert!(auth.store.set_passkey_only(user.id, true).unwrap());
        let right = || SignInRequest { username: "me".into(), password: "long password".into(), device_name: None };
        for _ in 0..3 {
            assert!(matches!(auth.sign_in(right(), &client()).await, Err(AuthError::PasskeyRequired)));
        }
        assert!(matches!(auth.sign_in(right(), &client()).await, Err(AuthError::RateLimited(_))));
    }

    #[test]
    fn a_name_earns_a_shorter_backoff_than_an_address() {
        let auth = auth();
        let t0 = Instant::now();
        for _ in 0..30 {
            auth.limiter.failure("ip:10.0.0.1", t0);
            auth.user_limiter.failure("user:me", t0);
        }
        assert_eq!(auth.limiter.check("ip:10.0.0.1", t0), Err(MAX_ADDRESS_DELAY));
        assert_eq!(auth.user_limiter.check("user:me", t0), Err(MAX_USER_DELAY));
    }

    #[tokio::test]
    async fn a_burst_of_guesses_meets_the_backoff() {
        let auth = Arc::new(auth());
        auth.store.create_user("me", &password::hash("long password".into()).await.unwrap()).unwrap();
        let guesses = (0..8).map(|i| {
            let auth = auth.clone();
            tokio::spawn(async move {
                let req = SignInRequest { username: "me".into(), password: format!("guess {i}"), device_name: None };
                auth.sign_in(req, &client()).await
            })
        });
        let mut wrong = 0;
        for guess in guesses {
            match guess.await.unwrap() {
                Err(AuthError::InvalidCredentials) => wrong += 1,
                Err(AuthError::RateLimited(_)) => {}
                other => panic!("{:?}", other.map(|s| s.user)),
            }
        }
        assert_eq!(wrong, 3, "only the free attempts are checked");
    }

    #[tokio::test]
    async fn changing_the_password_signs_out_everything_else() {
        let auth = auth();
        auth.store.create_user("me", &password::hash("long password".into()).await.unwrap()).unwrap();
        let sign_in = |device: Option<&str>| SignInRequest {
            username: "me".into(),
            password: "long password".into(),
            device_name: device.map(Into::into),
        };
        let Issued::Cookie(a) = auth.sign_in(sign_in(None), &client()).await.unwrap().issued else { panic!() };
        let Issued::DeviceToken(b) = auth.sign_in(sign_in(Some("pc")), &client()).await.unwrap().issued else {
            panic!()
        };
        let principal = auth.authenticate(Some(&a), None, &client()).unwrap();
        let change = |current: &str| ChangePasswordRequest {
            current_password: current.into(),
            new_password: "new password".into(),
        };
        assert!(matches!(
            auth.change_password(&principal, change("wrong"), &client()).await,
            Err(AuthError::InvalidCredentials)
        ));
        let pairing = auth.start_pairing("desk", None, &client()).unwrap();
        auth.pairing_by_code(&principal, &pairing.code, Some(true), &client()).unwrap();
        auth.change_password(&principal, change("long password"), &client()).await.unwrap();
        assert!(auth.authenticate(Some(&a), None, &client()).is_some());
        assert!(auth.authenticate(None, Some(&b), &client()).is_none());
        let poll = auth.poll_pairing(&pairing.id, &pairing.poll_secret, &client());
        assert!(matches!(poll, Err(AuthError::NotFound(_))), "the approved pairing went with the old password");
    }
}
