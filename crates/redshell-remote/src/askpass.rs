//! RedShell as OpenSSH's askpass helper.
//!
//! When ssh needs a password, a key passphrase or a yes/no answer and
//! `SSH_ASKPASS_REQUIRE=force` is set, it runs `$SSH_ASKPASS <prompt>` and
//! reads the answer from the helper's stdout. RedShell points `SSH_ASKPASS`
//! at its own executable and sets [`CHANNEL_ENV`] to the app's broker and a
//! token issued for that one ssh process. Started that way, `main` runs
//! [`helper_main`]: it sends one [`HelperRequest`] line to the broker and
//! prints the answer of the [`HelperReply`] line it gets back.
//!
//! `SSH_ASKPASS_REQUIRE` needs OpenSSH 8.4 or later ([`OpenSshVersion`]);
//! older clients ignore it and keep prompting in the terminal.
//!
//! The broker lives in the app. Through [`Askpass`] it hands ssh processes
//! their environment ([`AskpassBroker::grant`]); [`Prompt`] tells it what ssh
//! asked.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use redshell_core::SessionId;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// Environment variable naming the broker and the token of one ssh process:
/// `<token>@<address>`.
pub const CHANNEL_ENV: &str = "REDSHELL_ASKPASS";

/// What the broker may do for one ssh process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AskpassMode {
    /// Started by the user (a tab, a tmux control attach, a key install): the
    /// user may be asked. `pane` is the session of the tab that runs ssh, so
    /// its questions appear in that tab's window; `None` for processes no
    /// pane owns.
    Interactive { pane: Option<SessionId> },
    /// Started on RedShell's own account (listings, uploads): only stored
    /// secrets answer, nothing is ever asked.
    Background,
}

/// Who one ssh process was pointed at. Stored secrets are released only for
/// prompts about this target.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AskpassTarget {
    /// The RedShell host name, which names its stored password.
    pub host: String,
    /// The user ssh logs in as, when RedShell knows it.
    pub user: Option<String>,
    /// The name the host appears under in ssh's prompts: its HostName, or
    /// the alias when ssh resolves nothing else.
    pub address: String,
    /// The key given with `-i` (absolute), for prompts that name no key.
    pub identity: Option<String>,
}

impl AskpassTarget {
    /// Whether `user@host` read from a prompt is this target.
    pub fn is(&self, user: &str, host: &str) -> bool {
        self.address.eq_ignore_ascii_case(host) && self.user.as_deref().is_none_or(|u| u == user)
    }
}

/// The askpass environment for one ssh process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskpassGrant {
    pub env: BTreeMap<String, String>,
    /// A stored password may answer password prompts. Background runs
    /// without one turn password authentication off, so the server never
    /// sees an empty password.
    pub password: bool,
}

/// Issues askpass environments for ssh processes (implemented by the app).
pub trait AskpassBroker: Send + Sync {
    /// The environment for one ssh `program` to `target`, or `None` when
    /// askpass does not apply (an ssh older than 8.4, or not yet probed).
    fn grant(&self, program: &str, target: &AskpassTarget, mode: AskpassMode) -> Option<AskpassGrant>;

    /// The process started with `env` ended; `denied` when the server
    /// refused authentication.
    fn finished(&self, env: &BTreeMap<String, String>, denied: bool);
}

/// A shared [`AskpassBroker`], as carried by SSH profiles.
#[derive(Clone)]
pub struct Askpass(pub Arc<dyn AskpassBroker>);

impl fmt::Debug for Askpass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Askpass")
    }
}

/// Where the helper finds the broker, and the token it presents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    pub address: SocketAddr,
    pub token: String,
}

impl Channel {
    pub fn parse(value: &str) -> Option<Self> {
        let (token, address) = value.split_once('@')?;
        Some(Self { address: address.parse().ok()?, token: token.to_owned() }).filter(|c| !c.token.is_empty())
    }

    /// The token of the ssh process started with `env`, if it was given one.
    pub fn token_in(env: &BTreeMap<String, String>) -> Option<String> {
        Some(Self::parse(env.get(CHANNEL_ENV)?)?.token)
    }
}

impl fmt::Display for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.token, self.address)
    }
}

/// The one line the helper sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperRequest {
    pub token: String,
    /// ssh's prompt (the helper's argument).
    pub prompt: String,
    /// `SSH_ASKPASS_PROMPT`: `confirm` for yes/no confirmations, `none` for
    /// notices ssh kills the helper after.
    pub hint: Option<String>,
    /// The asking process (ssh itself, or a ProxyJump child of it).
    pub ppid: Option<u32>,
}

/// The one line the broker answers with; no answer means refused.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct HelperReply {
    pub answer: Option<Zeroizing<String>>,
}

impl HelperReply {
    /// The reply as one line, in memory wiped on drop.
    pub fn to_line(&self) -> Zeroizing<Vec<u8>> {
        let mut line = Zeroizing::new(Vec::with_capacity(64));
        serde_json::to_writer(&mut *line, self).expect("a reply serializes");
        line.push(b'\n');
        line
    }
}

/// How long the helper waits for the app to accept the connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Runs the askpass helper when ssh started this process as one, and
/// returns its exit code; `None` when [`CHANNEL_ENV`] is not set.
///
/// The answer goes to stdout. Exits non-zero, quickly, when the app is
/// unreachable or refuses; ssh then treats the prompt as unanswered.
pub fn helper_main() -> Option<i32> {
    let channel = std::env::var(CHANNEL_ENV).ok()?;
    let prompt = std::env::args_os().nth(1).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let hint = std::env::var("SSH_ASKPASS_PROMPT").ok();
    Some(match ask(&channel, prompt, hint) {
        Ok(Some(answer)) => {
            let mut out = std::io::stdout().lock();
            let written =
                out.write_all(answer.as_bytes()).and_then(|()| out.write_all(b"\n")).and_then(|()| out.flush());
            i32::from(written.is_err())
        }
        Ok(None) => 1,
        Err(err) => {
            eprintln!("RedShell askpass: {err}");
            1
        }
    })
}

/// Sends one request on `channel` and waits for the answer.
fn ask(channel: &str, prompt: String, hint: Option<String>) -> std::io::Result<Option<Zeroizing<String>>> {
    let invalid = || std::io::Error::new(std::io::ErrorKind::InvalidInput, "malformed askpass channel");
    let channel = Channel::parse(channel).ok_or_else(invalid)?;
    let stream = TcpStream::connect_timeout(&channel.address, CONNECT_TIMEOUT)?;
    let request = HelperRequest { token: channel.token, prompt, hint, ppid: parent_id() };
    let mut line = serde_json::to_vec(&request)?;
    line.push(b'\n');
    (&stream).write_all(&line)?;
    // No read timeout: the user may take a while. The app going away closes the socket.
    let mut reply = Zeroizing::new(String::new());
    BufReader::new(&stream).read_line(&mut reply)?;
    let reply: HelperReply = serde_json::from_str(&reply)?;
    Ok(reply.answer)
}

#[cfg(unix)]
fn parent_id() -> Option<u32> {
    Some(std::os::unix::process::parent_id())
}

#[cfg(windows)]
fn parent_id() -> Option<u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    let me = std::process::id();
    // SAFETY: the snapshot handle is checked and closed; the entry is a
    // plain struct sized as the API requires.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut parent = None;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            if entry.th32ProcessID == me {
                parent = Some(entry.th32ParentProcessID);
                break;
            }
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        parent
    }
}

#[cfg(not(any(unix, windows)))]
fn parent_id() -> Option<u32> {
    None
}

/// What ssh asked, from its prompt text and `SSH_ASKPASS_PROMPT` hint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prompt {
    /// `user@host's password:`, or a keyboard-interactive `(user@host) Password:`.
    Password { user: String, host: String },
    /// A key passphrase; `key` is the path when the prompt names it.
    Passphrase { key: Option<String> },
    /// A host key ssh does not know yet: answer `yes` to trust it.
    HostKey(HostKey),
    /// A yes/no confirmation (`confirm` hint).
    Confirm { text: String },
    /// A notice shown until ssh kills the helper (`none` hint), such as
    /// "touch your security key".
    Notice { text: String },
    /// Anything else: one-time codes, PINs, password changes.
    Other { text: String },
}

/// An unknown host key, as ssh describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKey {
    /// `name (address)` as ssh prints it; empty when not found.
    pub host: String,
    /// `ED25519`, `ECDSA`, …; empty when not found.
    pub key_type: String,
    /// `SHA256:…`; empty when not found.
    pub fingerprint: String,
    /// ssh's whole message.
    pub text: String,
}

impl Prompt {
    pub fn classify(text: &str, hint: Option<&str>) -> Self {
        match hint {
            Some("confirm") => return Self::Confirm { text: text.trim().to_owned() },
            Some("none") => return Self::Notice { text: text.trim().to_owned() },
            _ => {}
        }
        if text.contains("Are you sure you want to continue connecting") {
            return Self::HostKey(HostKey::parse(text));
        }
        let line = text.trim();
        Self::password(line).or_else(|| Self::passphrase(line)).unwrap_or_else(|| Self::Other { text: line.to_owned() })
    }

    fn password(line: &str) -> Option<Self> {
        if line.contains('\n') {
            return None;
        }
        // keyboard-interactive: `(user@host) <the server's own prompt>`.
        if let Some((who, asked)) = line.strip_prefix('(').and_then(|rest| rest.split_once(") ")) {
            let asked = asked.trim_end_matches(':').trim().to_ascii_lowercase();
            let password = asked == "password" || asked.ends_with("'s password") || asked.starts_with("password for ");
            return password.then(|| Self::user_at_host(who)).flatten();
        }
        Self::user_at_host(line.strip_suffix("'s password:")?)
    }

    fn user_at_host(who: &str) -> Option<Self> {
        let (user, host) = who.rsplit_once('@')?;
        (!user.is_empty() && !host.is_empty()).then(|| Self::Password { user: user.to_owned(), host: host.to_owned() })
    }

    /// `Enter passphrase for key '…':` (ssh), `Enter passphrase for "…":`
    /// (newer ssh-keygen), `Enter passphrase for …:` (ssh-add) and a bare
    /// `Enter passphrase:` (older ssh-keygen).
    fn passphrase(line: &str) -> Option<Self> {
        let rest = line.strip_suffix(':')?.strip_prefix("Enter passphrase")?;
        if rest.is_empty() {
            return Some(Self::Passphrase { key: None });
        }
        let path = rest.strip_prefix(" for ")?;
        let path = path.strip_prefix("key ").unwrap_or(path).trim();
        let path = ['\'', '"'].iter().find_map(|q| path.strip_prefix(*q)?.strip_suffix(*q)).unwrap_or(path);
        (!path.is_empty()).then(|| Self::Passphrase { key: Some(path.to_owned()) })
    }
}

impl HostKey {
    fn parse(text: &str) -> Self {
        let host = text
            .split_once("authenticity of host '")
            .and_then(|(_, rest)| rest.split_once("' can't be established"))
            .map(|(host, _)| host.to_owned());
        let (key_type, fingerprint) = text
            .lines()
            .find_map(|line| {
                let (kind, fingerprint) = line.trim().split_once(" key fingerprint is ")?;
                Some((kind.to_owned(), fingerprint.trim_end_matches('.').to_owned()))
            })
            .unzip();
        Self {
            host: host.unwrap_or_default(),
            key_type: key_type.unwrap_or_default(),
            fingerprint: fingerprint.unwrap_or_default(),
            text: text.trim().to_owned(),
        }
    }
}

/// The OpenSSH release of an ssh client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct OpenSshVersion {
    pub major: u32,
    pub minor: u32,
}

impl OpenSshVersion {
    /// Reads `ssh -V` output: `OpenSSH_9.6p1 Ubuntu-3ubuntu13, OpenSSL …`
    /// or `OpenSSH_for_Windows_8.1p1, LibreSSL 3.0.2`.
    pub fn parse(text: &str) -> Option<Self> {
        let rest = &text[text.find("OpenSSH_")? + "OpenSSH_".len()..];
        let rest = rest.strip_prefix("for_Windows_").unwrap_or(rest);
        let (major, rest) = rest.split_once('.')?;
        let minor: String = rest.chars().take_while(char::is_ascii_digit).collect();
        Some(Self { major: major.parse().ok()?, minor: minor.parse().ok()? })
    }

    /// Whether the client honours `SSH_ASKPASS_REQUIRE=force` (8.4+).
    pub fn honours_askpass_require(self) -> bool {
        self >= Self { major: 8, minor: 4 }
    }

    /// Runs `program -V`. Blocking; call from a background thread.
    pub fn detect(program: &str) -> Option<Self> {
        let spec = redshell_core::CommandSpec::new(program).arg("-V");
        let out = crate::process::batch_command(&spec).stdin(std::process::Stdio::null()).output().ok()?;
        // ssh prints its version on stderr.
        Self::parse(&String::from_utf8_lossy(&out.stderr))
            .or_else(|| Self::parse(&String::from_utf8_lossy(&out.stdout)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classify(text: &str) -> Prompt {
        Prompt::classify(text, None)
    }

    fn password(user: &str, host: &str) -> Prompt {
        Prompt::Password { user: user.into(), host: host.into() }
    }

    #[test]
    fn passwords() {
        assert_eq!(classify("deploy@prod.example.com's password: "), password("deploy", "prod.example.com"));
        assert_eq!(classify("me@::1's password: "), password("me", "::1"));
        assert_eq!(classify("john@corp.com@10.0.0.5's password: "), password("john@corp.com", "10.0.0.5"));
        assert_eq!(classify("(deploy@prod) Password: "), password("deploy", "prod"));
        assert_eq!(classify("(deploy@prod) Password for deploy@CORP: "), password("deploy", "prod"));
    }

    #[test]
    fn one_time_codes_and_password_changes_are_other() {
        for text in
            ["(deploy@prod) Verification code: ", "(deploy@prod) New password: ", "Enter PIN for ED25519-SK key /k: "]
        {
            assert_eq!(classify(text), Prompt::Other { text: text.trim().into() });
        }
    }

    #[test]
    fn passphrases() {
        let key = |k: &str| Prompt::Passphrase { key: Some(k.into()) };
        assert_eq!(classify("Enter passphrase for key '/home/me/.ssh/id_ed25519': "), key("/home/me/.ssh/id_ed25519"));
        assert_eq!(
            classify("Enter passphrase for key 'C:\\Users\\Me Too/.ssh/id_rsa': "),
            key("C:\\Users\\Me Too/.ssh/id_rsa")
        );
        assert_eq!(classify("Enter passphrase for \"/tmp/a b/key\": "), key("/tmp/a b/key"));
        assert_eq!(classify("Enter passphrase for /home/me/.ssh/id_rsa: "), key("/home/me/.ssh/id_rsa"));
        assert_eq!(classify("Enter passphrase: "), Prompt::Passphrase { key: None });
        assert!(matches!(classify("Enter passphrase (empty for no passphrase): "), Prompt::Other { .. }));
        assert!(matches!(classify("Enter new passphrase: "), Prompt::Other { .. }));
    }

    #[test]
    fn unknown_host_keys() {
        let text = "The authenticity of host 'box.example.com (192.0.2.7)' can't be established.\n\
                    ED25519 key fingerprint is SHA256:Pq2b1bS0eWm7Gx7HgyV3m0n8y4v0bU9f1o9Wm0YfQ2s.\n\
                    This key is not known by any other names.\n\
                    Are you sure you want to continue connecting (yes/no/[fingerprint])? ";
        let Prompt::HostKey(key) = classify(text) else { panic!("not a host key prompt") };
        assert_eq!(key.host, "box.example.com (192.0.2.7)");
        assert_eq!(key.key_type, "ED25519");
        assert_eq!(key.fingerprint, "SHA256:Pq2b1bS0eWm7Gx7HgyV3m0n8y4v0bU9f1o9Wm0YfQ2s");
        assert_eq!(key.text, text.trim());
        let old = "The authenticity of host 'x (1.2.3.4)' can't be established.\nECDSA key fingerprint is MD5:aa:bb.\n\
                   Are you sure you want to continue connecting (yes/no)? ";
        assert!(matches!(classify(old), Prompt::HostKey(HostKey { ref key_type, .. }) if key_type == "ECDSA"));
    }

    #[test]
    fn hints_decide_first() {
        let text = "Allow shared connection to box? ";
        assert_eq!(Prompt::classify(text, Some("confirm")), Prompt::Confirm { text: text.trim().into() });
        let touch = "Confirm user presence for key ED25519-SK SHA256:x";
        assert_eq!(Prompt::classify(touch, Some("none")), Prompt::Notice { text: touch.into() });
    }

    #[test]
    fn versions() {
        let v = |major, minor| Some(OpenSshVersion { major, minor });
        assert_eq!(OpenSshVersion::parse("OpenSSH_9.6p1 Ubuntu-3ubuntu13.5, OpenSSL 3.0.13 30 Jan 2024"), v(9, 6));
        assert_eq!(OpenSshVersion::parse("OpenSSH_for_Windows_8.1p1, LibreSSL 3.0.2\r\n"), v(8, 1));
        assert_eq!(OpenSshVersion::parse("OpenSSH_10.0p2 Debian-7"), v(10, 0));
        assert_eq!(OpenSshVersion::parse("ssh: command not found"), None);
        assert!(!OpenSshVersion { major: 8, minor: 1 }.honours_askpass_require());
        assert!(OpenSshVersion { major: 8, minor: 4 }.honours_askpass_require());
        assert!(OpenSshVersion { major: 10, minor: 0 }.honours_askpass_require());
    }

    #[test]
    fn channels_round_trip() {
        let channel = Channel { address: "127.0.0.1:4711".parse().unwrap(), token: "ab12".into() };
        assert_eq!(Channel::parse(&channel.to_string()), Some(channel));
        assert_eq!(Channel::parse("@127.0.0.1:1"), None);
        assert_eq!(Channel::parse("token"), None);
    }

    #[test]
    fn targets_match_user_and_host() {
        let target = AskpassTarget { address: "Box.example.com".into(), user: Some("me".into()), ..Default::default() };
        assert!(target.is("me", "box.example.com"));
        assert!(!target.is("root", "box.example.com"));
        assert!(!target.is("me", "jump.example.com"));
        let any_user = AskpassTarget { address: "box".into(), ..Default::default() };
        assert!(any_user.is("whoever", "box"));
    }
}
