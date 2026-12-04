//! The rules a saved SSH host follows, wherever it is saved: the desktop's
//! host editor and the server's hosts API both check a host with
//! [`validate`] before writing it.
//!
//! A host needs a name that is set, unique and safe on ssh's command line
//! (no leading `-`, no control characters), an address unless its name is
//! a `~/.ssh/config` alias, and a port from 1. Its startup command must not
//! pass for ssh options and must split like a shell command line, and each
//! port forward needs its ports, a target unless it is a SOCKS proxy, plain
//! addresses, and a listening address and port no other forward of the
//! host uses. A host only in `~/.ssh/config` is saved under its own name,
//! as an entry holding the fields that differ from the file
//! ([`imported_entry`]), which ssh layers over it.
//!
//! Turning form text into values (a port typed as text, extra arguments to
//! split) is the form's business; these rules see the values.

use std::fmt;

use super::{ForwardKind, PortForward, SshHost};

/// Why a host can't be saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostError {
    NameMissing,
    NameTaken,
    NameStartsWithDash,
    NameHasControlChars,
    /// Hosts from `~/.ssh/config` are saved under their alias.
    NameOfImportedHost,
    AddressMissing,
    AddressStartsWithDash,
    BadPort,
    /// ssh would read a command starting with `-` as its own options.
    StartupStartsWithDash,
    StartupUnbalancedQuotes,
    StartupHasControlChars,
    /// The forward at this index.
    Forward(usize, ForwardError),
}

/// Why one port forward can't be saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardError {
    BadBindPort,
    /// Another forward of the host listens on the same address and port.
    BindTaken,
    TargetMissing,
    BadTargetPort,
    /// The listening address starts with `-`, or holds spaces, slashes or
    /// control characters.
    BadBindAddress,
    /// The same, for the target.
    BadTargetAddress,
}

impl ForwardError {
    pub fn message(self) -> &'static str {
        match self {
            Self::BadBindPort | Self::BadTargetPort => "Enter a port from 1 to 65535.",
            Self::BindTaken => "Another forward of this host already listens there.",
            Self::TargetMissing => "Enter the host connections go to.",
            Self::BadBindAddress | Self::BadTargetAddress => "Enter a host name or an IP address.",
        }
    }
}

impl HostError {
    /// What to tell the user, next to the field it concerns.
    pub fn message(self) -> &'static str {
        match self {
            Self::NameMissing => "Give the host a name.",
            Self::NameTaken => "Another host already has this name.",
            Self::NameStartsWithDash => "A name can't start with “-”.",
            Self::NameHasControlChars => "A name can't contain control characters.",
            Self::NameOfImportedHost => "A host from ~/.ssh/config keeps its name there.",
            Self::AddressMissing => "Enter an address, or name the host after a ~/.ssh/config alias.",
            Self::AddressStartsWithDash => "An address can't start with “-”.",
            Self::BadPort => "Enter a port from 1 to 65535.",
            Self::StartupUnbalancedQuotes => "Close the quotes.",
            Self::StartupStartsWithDash => "A startup command can't start with “-”.",
            Self::StartupHasControlChars => "A startup command can't contain control characters.",
            Self::Forward(_, error) => error.message(),
        }
    }
}

/// The message, and for a forward which one it is (from 1).
impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Forward(index, error) => write!(f, "Port forward {}: {}", index + 1, error.message()),
            other => f.write_str(other.message()),
        }
    }
}

impl std::error::Error for HostError {}

/// What a host being saved takes the place of.
#[derive(Debug, Clone, Copy)]
pub enum Replacing<'a> {
    /// It is a new host.
    Nothing,
    /// The saved host of this name.
    Saved(&'a str),
    /// A host only in `~/.ssh/config`, as read from it.
    Imported(&'a SshHost),
}

/// Everything wrong with `host` taking the place of `replacing`, given the
/// `saved` hosts and the `aliases` of `~/.ssh/config`. Empty when it can be
/// saved.
pub fn validate(host: &SshHost, replacing: Replacing<'_>, saved: &[SshHost], aliases: &[SshHost]) -> Vec<HostError> {
    let (name, address) = (host.name.as_str(), host.host.as_str());
    let original = match replacing {
        Replacing::Saved(name) => Some(name),
        _ => None,
    };
    let name_error = if name.is_empty() {
        Some(HostError::NameMissing)
    } else if matches!(replacing, Replacing::Imported(h) if h.name != name) {
        Some(HostError::NameOfImportedHost)
    } else if name.starts_with('-') {
        Some(HostError::NameStartsWithDash)
    } else if name.chars().any(char::is_control) {
        Some(HostError::NameHasControlChars)
    } else if saved.iter().any(|h| h.name == name && Some(name) != original) {
        Some(HostError::NameTaken)
    } else {
        None
    };
    let address_error = if address.starts_with('-') {
        Some(HostError::AddressStartsWithDash)
    } else if address.is_empty() && !aliases.iter().any(|a| a.name == name) {
        Some(HostError::AddressMissing)
    } else {
        None
    };
    let port_error = (host.port == Some(0)).then_some(HostError::BadPort);
    let startup_error = host.startup_command.as_deref().and_then(startup_error);
    let mut errors: Vec<HostError> =
        [name_error, address_error, port_error, startup_error].into_iter().flatten().collect();
    errors.extend(forward_errors(&host.forwards));
    errors
}

/// What is wrong with a startup command: ssh must not take it for options,
/// and the shell must see it end where RedShell appends to it.
fn startup_error(command: &str) -> Option<HostError> {
    if command.trim_start().starts_with('-') {
        Some(HostError::StartupStartsWithDash)
    } else if command.chars().any(|c| c.is_control() && c != '\t') {
        Some(HostError::StartupHasControlChars)
    } else if shlex::split(command).is_none() {
        Some(HostError::StartupUnbalancedQuotes)
    } else {
        None
    }
}

/// What is wrong with each of `forwards`, in order, including two that
/// listen on the same address and port.
pub fn forward_errors(forwards: &[PortForward]) -> Vec<HostError> {
    let listens_where = |f: &PortForward| (f.kind == ForwardKind::Remote, f.bind_address.clone(), f.bind_port);
    let mut errors = Vec::new();
    for (index, forward) in forwards.iter().enumerate() {
        let problems = forward_problems(forward);
        let taken = problems.is_empty() && forwards[..index].iter().any(|f| listens_where(f) == listens_where(forward));
        errors.extend(
            problems.into_iter().chain(taken.then_some(ForwardError::BindTaken)).map(|e| HostError::Forward(index, e)),
        );
    }
    errors
}

/// What is wrong with one forward on its own.
fn forward_problems(f: &PortForward) -> Vec<ForwardError> {
    let targeted = f.kind != ForwardKind::Dynamic;
    let bad_address = |a: &Option<String>| a.as_deref().is_some_and(|a| !is_address(a));
    let checks = [
        (bad_address(&f.bind_address), ForwardError::BadBindAddress),
        (targeted && bad_address(&f.target_host), ForwardError::BadTargetAddress),
        (f.bind_port == 0, ForwardError::BadBindPort),
        (targeted && f.target_host.as_deref().is_none_or(str::is_empty), ForwardError::TargetMissing),
        (targeted && f.target_port.is_none_or(|p| p == 0), ForwardError::BadTargetPort),
    ];
    checks.into_iter().filter_map(|(wrong, error)| wrong.then_some(error)).collect()
}

/// Whether ssh can take `address` as a host in a forwarding specification:
/// not an option, and no spaces, slashes or control characters.
fn is_address(address: &str) -> bool {
    !address.starts_with('-') && !address.chars().any(|c| c.is_whitespace() || c.is_control() || c == '/')
}

/// What is written for `host` saved over the `~/.ssh/config` host `base`:
/// only the fields that differ, which ssh layers over the file's entry.
pub fn imported_entry(base: &SshHost, host: SshHost) -> SshHost {
    fn changed<T: PartialEq + Default>(base: &T, value: T) -> T {
        if *base == value { T::default() } else { value }
    }
    SshHost {
        name: host.name,
        host: changed(&base.host, host.host),
        user: changed(&base.user, host.user),
        port: changed(&base.port, host.port),
        identity_file: changed(&base.identity_file, host.identity_file),
        jump_host: changed(&base.jump_host, host.jump_host),
        extra_args: changed(&base.extra_args, host.extra_args),
        multiplexer: changed(&base.multiplexer, host.multiplexer),
        attach_session: changed(&base.attach_session, host.attach_session),
        group: changed(&base.group, host.group),
        tags: changed(&base.tags, host.tags),
        forward_agent: changed(&base.forward_agent, host.forward_agent),
        startup_command: changed(&base.startup_command, host.startup_command),
        forwards: changed(&base.forwards, host.forwards),
    }
}

/// The host an entry saved over the `~/.ssh/config` host `base` stands
/// for: `base` with the entry's fields laid over it (the reverse of
/// [`imported_entry`]).
pub fn layered(base: &SshHost, entry: &SshHost) -> SshHost {
    fn over<T: PartialEq + Default + Clone>(base: &T, value: &T) -> T {
        if *value == T::default() { base.clone() } else { value.clone() }
    }
    SshHost {
        name: entry.name.clone(),
        host: over(&base.host, &entry.host),
        user: over(&base.user, &entry.user),
        port: over(&base.port, &entry.port),
        identity_file: over(&base.identity_file, &entry.identity_file),
        jump_host: over(&base.jump_host, &entry.jump_host),
        extra_args: over(&base.extra_args, &entry.extra_args),
        multiplexer: over(&base.multiplexer, &entry.multiplexer),
        attach_session: over(&base.attach_session, &entry.attach_session),
        group: over(&base.group, &entry.group),
        tags: over(&base.tags, &entry.tags),
        forward_agent: over(&base.forward_agent, &entry.forward_agent),
        startup_command: over(&base.startup_command, &entry.startup_command),
        forwards: over(&base.forwards, &entry.forwards),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(name: &str, address: &str) -> SshHost {
        SshHost { name: name.into(), host: address.into(), ..Default::default() }
    }

    fn saved() -> Vec<SshHost> {
        vec![host("web", "w.example"), host("db", "d.example")]
    }

    fn aliases() -> Vec<SshHost> {
        vec![SshHost { user: Some("me".into()), port: Some(2200), ..host("box", "10.0.0.5") }]
    }

    fn errors(replacing: Replacing<'_>, host: &SshHost) -> Vec<HostError> {
        validate(host, replacing, &saved(), &aliases())
    }

    #[test]
    fn names_must_be_given_unique_and_safe() {
        let new = Replacing::Nothing;
        assert_eq!(errors(new, &host("", "a.example")), [HostError::NameMissing]);
        assert_eq!(errors(new, &host("web", "a.example")), [HostError::NameTaken]);
        assert_eq!(errors(new, &host("-oProxyCommand=x", "a.example")), [HostError::NameStartsWithDash]);
        assert_eq!(errors(new, &host("a\nb", "a.example")), [HostError::NameHasControlChars]);
        // A host keeps its own name, and may take one nobody else has.
        assert!(errors(Replacing::Saved("web"), &host("web", "w.example")).is_empty());
        assert!(errors(Replacing::Saved("web"), &host("www", "w.example")).is_empty());
        assert_eq!(errors(Replacing::Saved("web"), &host("db", "w.example")), [HostError::NameTaken]);
    }

    #[test]
    fn addresses_and_ports_are_checked() {
        let new = Replacing::Nothing;
        assert_eq!(errors(new, &host("a", "")), [HostError::AddressMissing]);
        assert_eq!(errors(new, &host("a", "-oProxyCommand=x")), [HostError::AddressStartsWithDash]);
        // A config alias needs no address: ssh resolves it.
        assert!(errors(new, &host("box", "")).is_empty());
        assert_eq!(errors(new, &SshHost { port: Some(0), ..host("a", "a.example") }), [HostError::BadPort]);
        let all = SshHost { port: Some(0), ..host("", "") };
        assert_eq!(errors(new, &all), [HostError::NameMissing, HostError::AddressMissing, HostError::BadPort]);
    }

    #[test]
    fn an_imported_host_keeps_its_name_and_saves_only_what_changed() {
        let base = &aliases()[0];
        assert_eq!(errors(Replacing::Imported(base), &host("lab-box", "10.0.0.5")), [HostError::NameOfImportedHost]);
        let edited = SshHost { user: Some("root".into()), group: Some("Lab".into()), ..base.clone() };
        assert!(errors(Replacing::Imported(base), &edited).is_empty());
        let expected =
            SshHost { name: "box".into(), user: Some("root".into()), group: Some("Lab".into()), ..Default::default() };
        assert_eq!(imported_entry(base, edited.clone()), expected);
        assert_eq!(layered(base, &expected), edited);
    }

    #[test]
    fn startup_commands_cant_pass_for_options() {
        for (command, error) in [
            ("-oProxyCommand=x", Some(HostError::StartupStartsWithDash)),
            ("  -x", Some(HostError::StartupStartsWithDash)),
            ("echo 'open", Some(HostError::StartupUnbalancedQuotes)),
            ("ls\u{1b}", Some(HostError::StartupHasControlChars)),
            ("cd /srv && htop  # go", None),
        ] {
            let h = SshHost { startup_command: Some(command.into()), ..host("a", "a.example") };
            assert_eq!(errors(Replacing::Nothing, &h), error.into_iter().collect::<Vec<_>>(), "{command}");
        }
    }

    fn forward(kind: ForwardKind, bind_port: u16, target: Option<(&str, u16)>) -> PortForward {
        PortForward {
            kind,
            bind_port,
            target_host: target.map(|(h, _)| h.into()),
            target_port: target.map(|(_, p)| p),
            ..Default::default()
        }
    }

    #[test]
    fn forwards_need_ports_a_target_and_plain_addresses() {
        use ForwardError::*;
        let good = forward(ForwardKind::Local, 8080, Some(("db", 5432)));
        assert!(forward_errors(std::slice::from_ref(&good)).is_empty());
        let empty = forward(ForwardKind::Local, 0, None);
        assert_eq!(
            forward_errors(&[empty]),
            [BadBindPort, TargetMissing, BadTargetPort].map(|e| HostError::Forward(0, e))
        );
        for (bad, error) in [
            (PortForward { bind_address: Some("-oProxyCommand=x".into()), ..good.clone() }, BadBindAddress),
            (PortForward { target_host: Some("a b".into()), ..good.clone() }, BadTargetAddress),
            (PortForward { target_host: Some("a/b".into()), ..good.clone() }, BadTargetAddress),
        ] {
            assert_eq!(forward_errors(&[bad]), [HostError::Forward(0, error)]);
        }
        // A SOCKS proxy needs only its port; its target is not looked at.
        let socks = PortForward { target_host: Some("-x".into()), ..forward(ForwardKind::Dynamic, 1080, None) };
        assert!(forward_errors(&[socks]).is_empty());
    }

    #[test]
    fn two_forwards_cant_listen_on_the_same_port() {
        let socks = forward(ForwardKind::Dynamic, 1080, None);
        let remote = forward(ForwardKind::Remote, 1080, Some(("localhost", 80)));
        assert!(forward_errors(&[socks.clone(), remote]).is_empty(), "a remote port is on the host");
        assert_eq!(forward_errors(&[socks.clone(), socks]), [HostError::Forward(1, ForwardError::BindTaken)]);
        let message = HostError::Forward(1, ForwardError::BindTaken).to_string();
        assert_eq!(message, "Port forward 2: Another forward of this host already listens there.");
    }
}
