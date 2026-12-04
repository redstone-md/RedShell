//! The askpass broker: answers the RedShell askpass helpers that ssh runs
//! (see `redshell_remote::askpass`).
//!
//! Every ssh process RedShell starts gets a fresh token ([`Broker::issue`])
//! naming the host it was pointed at and whether the user may be asked. A
//! helper presents that token with ssh's prompt over a loopback socket;
//! [`Policy`] decides between a stored secret, a refusal and asking the user.
//!
//! # For the UI
//!
//! Questions for the user arrive as [`AskpassEvent`]s on the receiver from
//! [`Broker::take_events`] (one consumer). Show each
//! [`AskpassEvent::Request`] and finish it with [`AskpassRequest::answer`],
//! [`AskpassRequest::confirm`] or [`AskpassRequest::cancel`] (dropping it
//! cancels). [`AskpassEvent::Closed`] withdraws a request still on screen:
//! ssh went away or it waited too long. A request names the pane whose ssh
//! asks ([`AskpassRequest::pane`], bound to the token when the pane spawned
//! ssh), so it can be shown in that pane's window.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use parking_lot::Mutex;
use redshell_core::SessionId;
use redshell_remote::askpass::{CHANNEL_ENV, Channel, HelperReply, HelperRequest, OpenSshVersion};
use redshell_remote::{AskpassBroker, AskpassGrant, AskpassMode, AskpassTarget, Prompt};
use std::sync::mpsc::{SyncSender, sync_channel};
use zeroize::Zeroizing;

use crate::secrets::{Secrets, normalize_key_path, passphrase_account, password_account};

/// How long a token is honoured after its ssh process started: long enough
/// for every prompt of a login (servers give up after two minutes).
const TOKEN_LIFETIME: Duration = Duration::from_secs(10 * 60);
/// How long a question waits for the user before it is withdrawn.
const QUESTION_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// How long a helper may take to send its request.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// Longest request line read from a helper.
const MAX_REQUEST: u64 = 64 * 1024;

/// What one prompt is about: a secret's account (or the prompt text) and
/// the process asking, so a ProxyJump child loading the same key is not
/// taken for a retry.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Subject {
    what: String,
    process: Option<u32>,
}

/// Who gave an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnsweredBy {
    /// A secret saved in the keychain.
    Store,
    /// The user typed it.
    User,
}

/// What one token allows.
struct Grant {
    target: AskpassTarget,
    mode: AskpassMode,
    expires: Instant,
    answered: HashMap<Subject, AnsweredBy>,
    cancelled: HashSet<Subject>,
}

/// A question for the user, before it is sent to the UI.
#[derive(Debug)]
pub struct Question {
    pub token: String,
    pub host: String,
    /// The pane whose ssh asks, if a pane started it.
    pub pane: Option<SessionId>,
    pub prompt: Prompt,
    /// The account a typed secret may be remembered under.
    pub account: Option<String>,
    /// The previous answer to this prompt was refused; who gave it.
    pub rejected: Option<AnsweredBy>,
    subject: Subject,
}

/// The policy's answer to one helper request.
#[derive(Debug)]
pub enum Decision {
    Answer(Zeroizing<String>),
    Refuse,
    Ask(Question),
}

/// Which prompts get which answers. Pure: no sockets, no UI.
///
/// * A stored password goes only to a prompt naming the user and host the
///   token was issued for (prompt text is the server's, and a ProxyJump
///   child shares the token: the jump host never sees the target's
///   password). A passphrase goes to a prompt naming its key.
/// * Each subject gets at most one automatic answer per token; asked again,
///   the answer was refused: a stored password is marked stale, and the
///   user is asked with the rejection flagged.
/// * Background tokens never ask the user.
#[derive(Default)]
pub struct Policy {
    grants: HashMap<String, Grant>,
}

impl Policy {
    pub fn issue(&mut self, token: String, target: AskpassTarget, mode: AskpassMode, now: Instant) {
        self.grants.retain(|_, g| g.expires > now);
        let grant =
            Grant { target, mode, expires: now + TOKEN_LIFETIME, answered: HashMap::new(), cancelled: HashSet::new() };
        self.grants.insert(token, grant);
    }

    /// The account whose stored secret may answer `request`. Look it up
    /// outside any lock (keychain reads can block) and pass the result to
    /// [`Self::decide`].
    pub fn account(&self, request: &HelperRequest) -> Option<String> {
        let grant = self.grants.get(&request.token)?;
        account_for(&grant.target, &Prompt::classify(&request.prompt, request.hint.as_deref()))
    }

    /// Decides `request`; `stored` is the secret of [`Self::account`], if any.
    pub fn decide(
        &mut self,
        request: &HelperRequest,
        stored: Option<Zeroizing<String>>,
        secrets: &Secrets,
        now: Instant,
    ) -> Decision {
        let Some(grant) = self.grants.get_mut(&request.token).filter(|g| g.expires > now) else {
            return Decision::Refuse;
        };
        let prompt = Prompt::classify(&request.prompt, request.hint.as_deref());
        let account = account_for(&grant.target, &prompt);
        let subject =
            Subject { what: account.clone().unwrap_or_else(|| request.prompt.clone()), process: request.ppid };
        if grant.cancelled.contains(&subject) {
            return Decision::Refuse;
        }
        let previous = grant.answered.get(&subject).copied();
        if let (Some(AnsweredBy::Store), Some(account)) = (previous, &account) {
            secrets.mark_stale(account);
        }
        if previous.is_none()
            && let Some(secret) = stored.filter(|_| account.is_some())
        {
            grant.answered.insert(subject, AnsweredBy::Store);
            return Decision::Answer(secret);
        }
        match grant.mode {
            AskpassMode::Background => Decision::Refuse,
            AskpassMode::Interactive { pane } => Decision::Ask(Question {
                token: request.token.clone(),
                host: grant.target.host.clone(),
                pane,
                prompt,
                account,
                rejected: previous,
                subject,
            }),
        }
    }

    /// The user answered `question`.
    pub fn answered(&mut self, question: &Question) {
        if let Some(grant) = self.grants.get_mut(&question.token) {
            grant.answered.insert(question.subject.clone(), AnsweredBy::User);
        }
    }

    /// The user cancelled `question`: ssh asking the same again is refused.
    pub fn cancelled(&mut self, question: &Question) {
        if let Some(grant) = self.grants.get_mut(&question.token) {
            grant.cancelled.insert(question.subject.clone());
        }
    }

    /// The process holding `token` ended. A login the server `denied` after a
    /// stored password was sent means that password is wrong.
    pub fn finished(&mut self, token: &str, denied: bool, secrets: &Secrets) {
        let Some(grant) = self.grants.remove(token) else { return };
        if denied {
            let stored = grant.answered.iter().filter(|(_, by)| **by == AnsweredBy::Store);
            for (subject, _) in stored.filter(|(s, _)| s.what == password_account(&grant.target.host)) {
                secrets.mark_stale(&subject.what);
            }
        }
    }
}

/// The account of the secret that answers `prompt` for `target`: its
/// password only when the prompt names the target's user and host.
fn account_for(target: &AskpassTarget, prompt: &Prompt) -> Option<String> {
    match prompt {
        Prompt::Password { user, host } if target.is(user, host) => Some(password_account(&target.host)),
        Prompt::Passphrase { key } => {
            key_path(key.as_deref(), target.identity.as_deref()).map(|key| passphrase_account(&key))
        }
        _ => None,
    }
}

/// The key a passphrase prompt is about: the path it names (ssh cuts paths
/// at 100 characters, so a cut-off prefix of `identity` means `identity`),
/// or `identity` when it names none.
fn key_path(named: Option<&str>, identity: Option<&str>) -> Option<String> {
    let (named, identity) = (named.map(normalize_key_path), identity.map(normalize_key_path));
    match (named.as_deref(), identity.as_deref()) {
        (Some(named), Some(identity)) if named.chars().count() == 100 && identity.starts_with(named) => {
            Some(identity.to_owned())
        }
        (Some(named), _) => Some(named.to_owned()),
        (None, identity) => identity.map(str::to_owned),
    }
}

/// Identifies a request while it is shown.
pub type RequestId = u64;

/// What the broker tells the UI.
#[derive(Debug)]
pub enum AskpassEvent {
    Request(AskpassRequest),
    /// The request is void (ssh went away, or nobody answered in time):
    /// close its dialog.
    Closed(RequestId),
}

/// A question for the user from an ssh process they started.
#[derive(Debug)]
pub struct AskpassRequest {
    pub id: RequestId,
    /// The RedShell host the ssh process was started for (a ProxyJump hop
    /// may be asking about another host: see the prompt).
    pub host: String,
    /// The session of the pane whose ssh asks; `None` for processes no pane
    /// owns (a tmux control attach, a key install).
    pub pane: Option<SessionId>,
    pub prompt: Prompt,
    /// A "remember" checkbox applies: the answer can be kept in the keychain.
    pub remember: bool,
    /// The previous answer to this question was refused: the saved secret
    /// or what the user typed.
    pub rejected: Option<AnsweredBy>,
    responder: Responder,
}

impl AskpassRequest {
    /// Answers with what the user typed (password, passphrase, code). With
    /// `remember` (honoured when [`Self::remember`] is set) it is stored in
    /// the keychain.
    pub fn answer(mut self, secret: Zeroizing<String>, remember: bool) {
        self.responder.send(Reply::Answer { secret, remember });
    }

    /// Answers a host key or yes/no question.
    pub fn confirm(self, yes: bool) {
        match yes {
            true => self.answer(Zeroizing::new("yes".into()), false),
            false => self.cancel(),
        }
    }

    pub fn cancel(mut self) {
        self.responder.send(Reply::Cancel);
    }
}

#[derive(Debug)]
enum Reply {
    Answer {
        secret: Zeroizing<String>,
        remember: bool,
    },
    Cancel,
    /// The helper disconnected (ssh killed it or exited).
    Gone,
}

/// Sends the UI's reply once; dropped unanswered, it cancels.
#[derive(Debug)]
struct Responder(Option<SyncSender<Reply>>);

impl Responder {
    fn send(&mut self, reply: Reply) {
        if let Some(tx) = self.0.take() {
            let _ = tx.send(reply);
        }
    }
}

impl Drop for Responder {
    fn drop(&mut self) {
        self.send(Reply::Cancel);
    }
}

enum Probe {
    Running,
    Done(Option<OpenSshVersion>),
}

struct Shared {
    address: SocketAddr,
    helper: PathBuf,
    secrets: Arc<Secrets>,
    policy: Mutex<Policy>,
    versions: Mutex<HashMap<String, Probe>>,
    events: UnboundedSender<AskpassEvent>,
    next_id: AtomicU64,
}

/// The broker: a loopback listener on a thread of its own, one thread per
/// helper connection.
pub struct Broker {
    shared: Arc<Shared>,
    events: Mutex<Option<UnboundedReceiver<AskpassEvent>>>,
}

impl Broker {
    /// Starts listening. `helper` is the executable ssh runs as askpass
    /// (RedShell itself).
    pub fn start(secrets: Arc<Secrets>, helper: PathBuf) -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let (tx, rx) = unbounded();
        let shared = Arc::new(Shared {
            address: listener.local_addr()?,
            helper,
            secrets,
            policy: Mutex::default(),
            versions: Mutex::default(),
            events: tx,
            next_id: AtomicU64::new(1),
        });
        let serving = shared.clone();
        std::thread::Builder::new().name("redshell-askpass".into()).spawn(move || {
            for stream in listener.incoming().flatten() {
                let shared = serving.clone();
                let spawned = std::thread::Builder::new()
                    .name("redshell-askpass-conn".into())
                    .spawn(move || shared.serve(stream));
                if let Err(err) = spawned {
                    log::warn!("askpass: {err}");
                }
            }
        })?;
        Ok(Self { shared, events: Mutex::new(Some(rx)) })
    }

    /// Questions for the user; the first caller gets the receiver.
    pub fn take_events(&self) -> Option<UnboundedReceiver<AskpassEvent>> {
        self.events.lock().take()
    }

    /// Finds out, off this thread, whether `program` is an ssh that honours
    /// `SSH_ASKPASS_REQUIRE`. Until it is known, ssh runs without askpass.
    pub fn probe(&self, program: &str) {
        self.shared.honours_askpass(program);
    }

    /// Whether the probe of `program` is done, so its processes get askpass
    /// if it honours it.
    pub fn probed(&self, program: &str) -> bool {
        matches!(self.shared.versions.lock().get(program), Some(Probe::Done(_)))
    }

    /// The askpass environment for one process pointed at `target`, without
    /// checking the ssh version.
    pub fn issue(&self, target: AskpassTarget, mode: AskpassMode) -> BTreeMap<String, String> {
        let token = new_token();
        let channel = Channel { address: self.shared.address, token: token.clone() };
        self.shared.policy.lock().issue(token, target, mode, Instant::now());
        BTreeMap::from([
            ("SSH_ASKPASS".to_owned(), self.shared.helper.display().to_string()),
            ("SSH_ASKPASS_REQUIRE".to_owned(), "force".to_owned()),
            (CHANNEL_ENV.to_owned(), channel.to_string()),
        ])
    }
}

impl AskpassBroker for Broker {
    fn grant(&self, program: &str, target: &AskpassTarget, mode: AskpassMode) -> Option<AskpassGrant> {
        if !self.shared.honours_askpass(program) {
            return None;
        }
        let password = match mode {
            AskpassMode::Interactive { .. } => true,
            AskpassMode::Background => self.shared.secrets.usable(&password_account(&target.host)).is_some(),
        };
        Some(AskpassGrant { env: self.issue(target.clone(), mode), password })
    }

    fn finished(&self, env: &BTreeMap<String, String>, denied: bool) {
        if let Some(token) = Channel::token_in(env) {
            self.shared.policy.lock().finished(&token, denied, &self.shared.secrets);
        }
    }
}

/// 128 random bits, hex encoded.
fn new_token() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the OS random source works");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl Shared {
    fn honours_askpass(self: &Arc<Self>, program: &str) -> bool {
        let mut versions = self.versions.lock();
        match versions.get(program) {
            Some(Probe::Done(version)) => version.is_some_and(OpenSshVersion::honours_askpass_require),
            Some(Probe::Running) => false,
            None => {
                versions.insert(program.to_owned(), Probe::Running);
                let (shared, program) = (self.clone(), program.to_owned());
                std::thread::spawn(move || {
                    let version = OpenSshVersion::detect(&program);
                    log::debug!("askpass: `{program}` is {version:?}");
                    shared.versions.lock().insert(program, Probe::Done(version));
                });
                false
            }
        }
    }

    /// Answers one helper connection.
    fn serve(&self, stream: TcpStream) {
        if let Err(err) = self.answer(&stream) {
            log::debug!("askpass: {err}");
        }
        let _ = stream.shutdown(Shutdown::Both);
    }

    fn answer(&self, stream: &TcpStream) -> std::io::Result<()> {
        stream.set_read_timeout(Some(REQUEST_TIMEOUT))?;
        let mut line = String::new();
        BufReader::new(stream.take(MAX_REQUEST)).read_line(&mut line)?;
        let request: HelperRequest = serde_json::from_str(&line)?;
        stream.set_read_timeout(None)?;
        // Two steps, so the keychain is never read under the policy lock.
        let account = self.policy.lock().account(&request);
        let stored = account.and_then(|a| self.secrets.usable(&a));
        let decision = self.policy.lock().decide(&request, stored, &self.secrets, Instant::now());
        let answer = match decision {
            Decision::Answer(secret) => Some(secret),
            Decision::Refuse => None,
            Decision::Ask(question) => self.ask_user(stream, question)?,
        };
        let mut writer = stream;
        writer.write_all(&HelperReply { answer }.to_line())
    }

    /// Shows `question` to the user and waits for the answer.
    fn ask_user(&self, stream: &TcpStream, question: Question) -> std::io::Result<Option<Zeroizing<String>>> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = sync_channel(2);
        let request = AskpassRequest {
            id,
            host: question.host.clone(),
            pane: question.pane,
            prompt: question.prompt.clone(),
            remember: question.account.is_some() && self.secrets.persistent(),
            rejected: question.rejected,
            responder: Responder(Some(tx.clone())),
        };
        if self.events.unbounded_send(AskpassEvent::Request(request)).is_err() {
            return Ok(None);
        }
        // The helper sends nothing more: end of stream means it is gone.
        let mut watched = stream.try_clone()?;
        std::thread::spawn(move || {
            let _ = watched.read(&mut [0u8; 1]);
            let _ = tx.send(Reply::Gone);
        });
        match rx.recv_timeout(QUESTION_TIMEOUT) {
            Ok(Reply::Answer { secret, remember }) => {
                if let Some(account) = question.account.as_deref().filter(|_| remember) {
                    self.secrets.remember(account, &secret);
                }
                self.policy.lock().answered(&question);
                Ok(Some(secret))
            }
            Ok(Reply::Cancel) => {
                self.policy.lock().cancelled(&question);
                Ok(None)
            }
            Ok(Reply::Gone) | Err(_) => {
                let _ = self.events.unbounded_send(AskpassEvent::Closed(id));
                Ok(None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemoryStore;

    const TARGET_PASSWORD: &str = "target-pw";

    fn secrets() -> Secrets {
        Secrets::new(
            MemoryStore::default()
                .with(&password_account("prod"), TARGET_PASSWORD)
                .with(&passphrase_account("/home/me/.ssh/id_ed25519"), "key-pp"),
        )
    }

    fn issued(mode: AskpassMode) -> Policy {
        let target = AskpassTarget {
            host: "prod".into(),
            user: Some("deploy".into()),
            address: "prod.example.com".into(),
            identity: Some("/home/me/.ssh/id_ed25519".into()),
        };
        let mut policy = Policy::default();
        policy.issue("t".into(), target, mode, Instant::now());
        policy
    }

    fn ask(policy: &mut Policy, secrets: &Secrets, prompt: &str, ppid: u32) -> Decision {
        let request = HelperRequest { token: "t".into(), prompt: prompt.into(), hint: None, ppid: Some(ppid) };
        decide(policy, secrets, &request, Instant::now())
    }

    fn decide(policy: &mut Policy, secrets: &Secrets, request: &HelperRequest, now: Instant) -> Decision {
        let stored = policy.account(request).and_then(|a| secrets.usable(&a));
        policy.decide(request, stored, secrets, now)
    }

    fn answer(decision: Decision) -> String {
        match decision {
            Decision::Answer(secret) => secret.to_string(),
            other => panic!("expected an answer, got {other:?}"),
        }
    }

    const PASSWORD: &str = "deploy@prod.example.com's password: ";

    #[test]
    fn a_password_goes_only_to_the_host_it_belongs_to() {
        let (secrets, mut policy) = (secrets(), issued(AskpassMode::Background));
        assert!(matches!(ask(&mut policy, &secrets, "deploy@jump.example.com's password: ", 1), Decision::Refuse));
        assert!(matches!(ask(&mut policy, &secrets, "root@prod.example.com's password: ", 1), Decision::Refuse));
        assert_eq!(answer(ask(&mut policy, &secrets, "(deploy@PROD.example.com) Password: ", 1)), TARGET_PASSWORD);

        let mut interactive = issued(AskpassMode::Interactive { pane: None });
        let Decision::Ask(question) = ask(&mut interactive, &secrets, "me@jump's password: ", 1) else { panic!() };
        assert_eq!(question.account, None, "a jump host's password is not remembered under the target");
    }

    #[test]
    fn an_unknown_or_expired_token_is_refused() {
        let (secrets, mut policy) = (secrets(), issued(AskpassMode::Background));
        let request = HelperRequest { token: "nope".into(), prompt: PASSWORD.into(), hint: None, ppid: None };
        assert!(matches!(decide(&mut policy, &secrets, &request, Instant::now()), Decision::Refuse));
        let later = Instant::now() + TOKEN_LIFETIME + Duration::from_secs(1);
        let request = HelperRequest { token: "t".into(), ..request };
        assert!(matches!(decide(&mut policy, &secrets, &request, later), Decision::Refuse));
    }

    #[test]
    fn asked_twice_means_the_stored_password_was_refused() {
        let (secrets, mut policy) = (secrets(), issued(AskpassMode::Interactive { pane: None }));
        assert_eq!(answer(ask(&mut policy, &secrets, PASSWORD, 7)), TARGET_PASSWORD);
        let Decision::Ask(question) = ask(&mut policy, &secrets, PASSWORD, 7) else { panic!("the user is asked") };
        assert_eq!(question.rejected, Some(AnsweredBy::Store));
        assert_eq!(question.account.as_deref(), Some("ssh-password:prod"));
        assert!(secrets.usable("ssh-password:prod").is_none(), "stale");

        // A new token does not use the stale password either.
        let mut background = issued(AskpassMode::Background);
        assert!(matches!(ask(&mut background, &secrets, PASSWORD, 8), Decision::Refuse));

        // Until the user enters (and remembers) a new one.
        secrets.remember("ssh-password:prod", "new-pw");
        let mut next = issued(AskpassMode::Background);
        assert_eq!(answer(ask(&mut next, &secrets, PASSWORD, 9)), "new-pw");
    }

    #[test]
    fn a_background_login_the_server_denied_marks_the_password_stale() {
        let (secrets, mut policy) = (secrets(), issued(AskpassMode::Background));
        assert_eq!(answer(ask(&mut policy, &secrets, PASSWORD, 7)), TARGET_PASSWORD);
        policy.finished("t", true, &secrets);
        assert!(secrets.usable("ssh-password:prod").is_none());
        assert!(matches!(ask(&mut policy, &secrets, PASSWORD, 7), Decision::Refuse), "the token is gone");
    }

    #[test]
    fn a_proxy_jump_child_loading_the_same_key_is_not_a_retry() {
        let (secrets, mut policy) = (secrets(), issued(AskpassMode::Background));
        let prompt = "Enter passphrase for key '/home/me/.ssh/id_ed25519': ";
        assert_eq!(answer(ask(&mut policy, &secrets, prompt, 10)), "key-pp");
        assert_eq!(answer(ask(&mut policy, &secrets, prompt, 11)), "key-pp");
        assert!(matches!(ask(&mut policy, &secrets, prompt, 10), Decision::Refuse), "a retry by the same process");
    }

    #[test]
    fn a_prompt_naming_no_key_is_about_the_hosts_identity() {
        let (secrets, mut policy) = (secrets(), issued(AskpassMode::Background));
        assert_eq!(answer(ask(&mut policy, &secrets, "Enter passphrase: ", 1)), "key-pp");
        let cut = &"/home/me/.ssh/id_ed25519".repeat(5)[..100];
        assert_eq!(key_path(Some(cut), Some(&"/home/me/.ssh/id_ed25519".repeat(5))).unwrap().len(), 120);
    }

    #[test]
    fn background_never_asks() {
        let (secrets, mut policy) = (secrets(), issued(AskpassMode::Background));
        let host_key = "The authenticity of host 'x' can't be established.\nAre you sure you want to continue connecting (yes/no)? ";
        for prompt in [host_key, "(deploy@prod.example.com) Verification code: ", "Enter passphrase for key '/other': "]
        {
            assert!(matches!(ask(&mut policy, &secrets, prompt, 1), Decision::Refuse), "{prompt}");
        }
    }

    #[test]
    fn interactive_asks_and_a_cancel_sticks() {
        let (secrets, mut policy) = (secrets(), issued(AskpassMode::Interactive { pane: None }));
        let code = "(deploy@prod.example.com) Verification code: ";
        let Decision::Ask(question) = ask(&mut policy, &secrets, code, 1) else { panic!("asked") };
        assert!(
            matches!(question.prompt, Prompt::Other { .. })
                && question.rejected.is_none()
                && question.account.is_none()
        );
        policy.cancelled(&question);
        assert!(matches!(ask(&mut policy, &secrets, code, 1), Decision::Refuse));
    }

    #[test]
    fn a_question_names_the_pane_whose_ssh_asks() {
        let pane = redshell_core::new_session_id();
        let (secrets, mut policy) = (secrets(), Policy::default());
        policy.issue(
            "t".into(),
            AskpassTarget::default(),
            AskpassMode::Interactive { pane: Some(pane) },
            Instant::now(),
        );
        let Decision::Ask(question) = ask(&mut policy, &secrets, "Verification code: ", 1) else { panic!() };
        assert_eq!(question.pane, Some(pane));
    }

    #[test]
    fn a_typed_answer_refused_is_flagged_without_staling_the_store() {
        let secrets = Secrets::new(MemoryStore::default());
        let mut policy = issued(AskpassMode::Interactive { pane: None });
        let Decision::Ask(first) = ask(&mut policy, &secrets, PASSWORD, 1) else { panic!() };
        policy.answered(&first);
        let Decision::Ask(second) = ask(&mut policy, &secrets, PASSWORD, 1) else { panic!() };
        assert_eq!(second.rejected, Some(AnsweredBy::User));
    }
}
