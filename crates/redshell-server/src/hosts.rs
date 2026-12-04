//! The server's SSH hosts as the hosts API sees them: the `[[ssh.hosts]]`
//! entries of its `config.toml` and the hosts of the server user's
//! `~/.ssh/config`, the conversion from and to the wire type, and the
//! checks a host passes before it is saved.
//!
//! The checks are the desktop host editor's (which lives in the desktop
//! app and is not shared): a name that is set, unique and does not start
//! with `-`, no control characters, an address that does not start with
//! `-` (or none for a `~/.ssh/config` alias), a port from 1. A host only in
//! `~/.ssh/config` is saved under its own name, as an entry holding the
//! fields that differ from the file, which ssh layers over it.

use std::path::PathBuf;

use redshell_core::settings::{ForwardKind, MultiplexerKind, PortForward, SshHost, SshSettings};
use redshell_protocol::{self as wire, HostOrigin, Multiplexer};
use redshell_remote::ssh_config;

/// Why a host cannot be saved or removed; the message is for the user.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HostError {
    #[error("give the host a name")]
    NameMissing,
    #[error("another host already has the name {0:?}")]
    NameTaken(String),
    #[error("a name can't start with \"-\"")]
    NameStartsWithDash,
    #[error("a name can't contain control characters")]
    NameHasControlChars,
    #[error("a host from ~/.ssh/config keeps its name there")]
    NameOfImportedHost,
    #[error("enter an address, or name the host after a ~/.ssh/config alias")]
    AddressMissing,
    #[error("an address can't start with \"-\"")]
    AddressStartsWithDash,
    #[error("enter a port from 1 to 65535")]
    BadPort,
    #[error("a startup command can't start with \"-\" or contain control characters")]
    BadStartupCommand,
    #[error(
        "port forward {0}: give it ports from 1 to 65535, a target unless it is a SOCKS proxy, and addresses without spaces or a leading \"-\""
    )]
    BadForward(usize),
    #[error("{0:?} is in ~/.ssh/config on the server; remove it there")]
    Imported(String),
    #[error("no host is named {0:?}")]
    NotFound(String),
}

/// The saved hosts and the `~/.ssh/config` hosts not saved over.
pub struct HostBook<'a> {
    ssh: &'a mut SshSettings,
    /// `~/.ssh/config` hosts, with what RedShell reads of them.
    aliases: Vec<SshHost>,
}

impl<'a> HostBook<'a> {
    /// Reads `~/.ssh/config` when `ssh` imports it.
    pub fn load(ssh: &'a mut SshSettings) -> Self {
        let aliases = if ssh.import_ssh_config { ssh_config::load(ssh.ssh_config_path.as_deref()) } else { Vec::new() };
        let aliases = aliases
            .into_iter()
            .map(|a| SshHost {
                name: a.alias,
                host: a.hostname.unwrap_or_default(),
                user: a.user,
                port: a.port,
                ..Default::default()
            })
            .collect();
        Self { ssh, aliases }
    }

    /// Every host: the saved ones, then those only in `~/.ssh/config`.
    pub fn list(&self) -> Vec<wire::SshHost> {
        let saved = self.ssh.hosts.iter().map(|h| to_wire(h, HostOrigin::Redshell));
        let imported = self.aliases.iter().filter(|a| self.saved(&a.name).is_none());
        saved.chain(imported.map(|h| to_wire(h, HostOrigin::SshConfig))).collect()
    }

    /// Saves `host` over the host named `replacing`, or as a new one; the
    /// host as listed afterwards.
    pub fn save(&mut self, replacing: Option<&str>, host: SshHost) -> Result<wire::SshHost, HostError> {
        let index = replacing.and_then(|name| self.saved(name));
        let imported = match (replacing, index) {
            (Some(name), None) => Some(self.alias(name).ok_or_else(|| HostError::NotFound(name.to_owned()))?.clone()),
            _ => None,
        };
        self.check(index, imported.as_ref(), &host)?;
        let entry = match &imported {
            Some(base) => differences(base, host.clone()),
            None => host.clone(),
        };
        match index {
            Some(i) => self.ssh.hosts[i] = entry,
            None => self.ssh.hosts.push(entry),
        }
        Ok(to_wire(&host, HostOrigin::Redshell))
    }

    /// Removes the saved host `name`.
    pub fn remove(&mut self, name: &str) -> Result<(), HostError> {
        match self.saved(name) {
            Some(i) => {
                self.ssh.hosts.remove(i);
                Ok(())
            }
            None if self.alias(name).is_some() => Err(HostError::Imported(name.to_owned())),
            None => Err(HostError::NotFound(name.to_owned())),
        }
    }

    fn saved(&self, name: &str) -> Option<usize> {
        self.ssh.hosts.iter().position(|h| h.name == name)
    }

    fn alias(&self, name: &str) -> Option<&SshHost> {
        self.aliases.iter().find(|a| a.name == name)
    }

    /// What is wrong with `host` taking the place of the saved host at
    /// `index`, or of the `imported` one.
    fn check(&self, index: Option<usize>, imported: Option<&SshHost>, host: &SshHost) -> Result<(), HostError> {
        let (name, address) = (host.name.as_str(), host.host.as_str());
        let taken = self.ssh.hosts.iter().enumerate().any(|(i, h)| h.name == name && Some(i) != index);
        if name.is_empty() {
            Err(HostError::NameMissing)
        } else if imported.is_some_and(|base| base.name != name) {
            Err(HostError::NameOfImportedHost)
        } else if name.starts_with('-') {
            Err(HostError::NameStartsWithDash)
        } else if name.chars().any(char::is_control) {
            Err(HostError::NameHasControlChars)
        } else if taken {
            Err(HostError::NameTaken(name.to_owned()))
        } else if address.starts_with('-') {
            Err(HostError::AddressStartsWithDash)
        } else if address.is_empty() && self.alias(name).is_none() {
            Err(HostError::AddressMissing)
        } else if host.port == Some(0) {
            Err(HostError::BadPort)
        } else if host
            .startup_command
            .as_deref()
            .is_some_and(|c| c.trim_start().starts_with('-') || c.chars().any(|c| c.is_control() && c != '\t'))
        {
            Err(HostError::BadStartupCommand)
        } else if let Some(index) = host.forwards.iter().position(|f| !forward_is_valid(f)) {
            Err(HostError::BadForward(index + 1))
        } else {
            Ok(())
        }
    }
}

/// The fields of `host` that differ from the `~/.ssh/config` host `base`.
fn differences(base: &SshHost, host: SshHost) -> SshHost {
    fn changed<T: PartialEq + Default>(base: &T, value: T) -> T {
        if *base == value { T::default() } else { value }
    }
    SshHost {
        name: host.name,
        host: changed(&base.host, host.host),
        user: changed(&base.user, host.user),
        port: changed(&base.port, host.port),
        ..host
    }
}

fn to_wire(host: &SshHost, origin: HostOrigin) -> wire::SshHost {
    wire::SshHost {
        name: host.name.clone(),
        host: host.host.clone(),
        user: host.user.clone(),
        port: host.port,
        identity_file: host.identity_file.as_ref().map(|p| p.display().to_string()),
        jump_host: host.jump_host.clone(),
        extra_args: host.extra_args.clone(),
        multiplexer: host.multiplexer.map(|m| match m {
            MultiplexerKind::Tmux => Multiplexer::Tmux,
            MultiplexerKind::Screen => Multiplexer::Screen,
        }),
        attach_session: host.attach_session.clone(),
        group: host.group.clone(),
        forward_agent: host.forward_agent,
        startup_command: host.startup_command.clone(),
        forwards: host.forwards.iter().map(forward_to_wire).collect(),
        tags: host.tags.clone(),
        origin,
    }
}

/// Whether ssh can be given `f` as it is: ports set, a target for local and
/// remote forwards, and no address it could read as an option.
fn forward_is_valid(f: &PortForward) -> bool {
    let address_ok =
        |a: &Option<String>| a.as_deref().is_none_or(|a| !a.starts_with('-') && !a.contains(char::is_whitespace));
    let target_ok = match f.kind {
        ForwardKind::Dynamic => true,
        ForwardKind::Local | ForwardKind::Remote => f.target_host.is_some() && f.target_port.is_some_and(|p| p > 0),
    };
    f.bind_port > 0 && target_ok && address_ok(&f.bind_address) && address_ok(&f.target_host)
}

fn forward_to_wire(f: &PortForward) -> wire::PortForward {
    wire::PortForward {
        kind: match f.kind {
            ForwardKind::Local => wire::ForwardKind::Local,
            ForwardKind::Remote => wire::ForwardKind::Remote,
            ForwardKind::Dynamic => wire::ForwardKind::Dynamic,
        },
        bind_address: f.bind_address.clone(),
        bind_port: f.bind_port,
        target_host: f.target_host.clone(),
        target_port: f.target_port,
        label: f.label.clone(),
        auto_start: f.auto_start,
    }
}

fn forward_from_wire(f: wire::PortForward) -> PortForward {
    let optional = |v: Option<String>| v.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    PortForward {
        kind: match f.kind {
            wire::ForwardKind::Local => ForwardKind::Local,
            wire::ForwardKind::Remote => ForwardKind::Remote,
            wire::ForwardKind::Dynamic => ForwardKind::Dynamic,
        },
        bind_address: optional(f.bind_address),
        bind_port: f.bind_port,
        target_host: optional(f.target_host),
        target_port: f.target_port,
        label: optional(f.label),
        auto_start: f.auto_start,
    }
}

/// A host from the wire, trimmed, with empty optional fields left unset.
pub fn from_wire(host: wire::SshHost) -> SshHost {
    let optional = |v: Option<String>| v.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    SshHost {
        name: host.name.trim().to_owned(),
        host: host.host.trim().to_owned(),
        user: optional(host.user),
        port: host.port,
        identity_file: optional(host.identity_file).map(PathBuf::from),
        jump_host: optional(host.jump_host),
        extra_args: host.extra_args,
        multiplexer: host.multiplexer.map(|m| match m {
            Multiplexer::Tmux => MultiplexerKind::Tmux,
            Multiplexer::Screen => MultiplexerKind::Screen,
        }),
        attach_session: optional(host.attach_session),
        group: optional(host.group),
        forward_agent: host.forward_agent,
        startup_command: optional(host.startup_command),
        forwards: host.forwards.into_iter().map(forward_from_wire).collect(),
        tags: host.tags.into_iter().map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(name: &str, address: &str) -> SshHost {
        SshHost { name: name.into(), host: address.into(), ..Default::default() }
    }

    fn book_of(ssh: &mut SshSettings) -> HostBook<'_> {
        let alias = SshHost { user: Some("pi".into()), ..host("pi", "pi.lan") };
        HostBook { ssh, aliases: vec![alias] }
    }

    #[test]
    fn checks_names_addresses_and_ports() {
        let mut ssh = SshSettings { hosts: vec![host("a", "a.lan")], ..Default::default() };
        let mut book = book_of(&mut ssh);
        let mut refused = |h| book.save(None, h).unwrap_err();
        assert_eq!(refused(host("a", "x")), HostError::NameTaken("a".into()));
        assert_eq!(refused(host("", "x")), HostError::NameMissing);
        assert_eq!(refused(host("-oProxyCommand=x", "x")), HostError::NameStartsWithDash);
        assert_eq!(refused(host("b\n", "x")), HostError::NameHasControlChars);
        assert_eq!(refused(host("b", "-x")), HostError::AddressStartsWithDash);
        assert_eq!(refused(host("b", "")), HostError::AddressMissing);
        assert_eq!(refused(SshHost { port: Some(0), ..host("b", "b.lan") }), HostError::BadPort);

        let mut book = book_of(&mut ssh);
        book.save(Some("a"), host("a", "new.lan")).unwrap();
        book.save(Some("a"), host("c", "c.lan")).unwrap();
        assert_eq!(book.save(Some("a"), host("d", "d")).unwrap_err(), HostError::NotFound("a".into()));
        assert_eq!(book.remove("pi").unwrap_err(), HostError::Imported("pi".into()));
        book.remove("c").unwrap();
        assert!(ssh.hosts.is_empty());
    }

    #[test]
    fn imported_hosts_are_listed_and_saved_as_their_differences() {
        let mut ssh = SshSettings::default();
        let mut book = book_of(&mut ssh);
        let listed = book.list();
        assert_eq!((listed[0].name.as_str(), listed[0].origin), ("pi", HostOrigin::SshConfig));
        assert_eq!(book.save(Some("pi"), host("pie", "pi.lan")).unwrap_err(), HostError::NameOfImportedHost);
        let changed = SshHost { user: Some("pi".into()), port: Some(2222), ..host("pi", "pi.lan") };
        let saved = book.save(Some("pi"), changed).unwrap();
        assert_eq!((saved.origin, saved.port), (HostOrigin::Redshell, Some(2222)));
        assert_eq!(book.list().len(), 1, "saved over, listed once");
        assert_eq!(ssh.hosts, [SshHost { port: Some(2222), ..host("pi", "") }], "only what differs");
    }

    #[test]
    fn startup_commands_and_forwards_are_checked() {
        let mut ssh = SshSettings::default();
        let mut book = book_of(&mut ssh);
        let mut bad = host("box", "box.example");
        bad.startup_command = Some("-oProxyCommand=x".into());
        assert_eq!(book.save(None, bad), Err(HostError::BadStartupCommand));
        let mut bad = host("box", "box.example");
        bad.forwards = vec![PortForward { bind_port: 8080, ..Default::default() }];
        assert_eq!(book.save(None, bad), Err(HostError::BadForward(1)));
        let mut good = host("box", "box.example");
        good.startup_command = Some("cd /srv && ls".into());
        good.forwards = vec![PortForward { kind: ForwardKind::Dynamic, bind_port: 1080, ..Default::default() }];
        assert!(book.save(None, good).is_ok());
    }

    #[test]
    fn wire_hosts_are_trimmed() {
        let wire = wire::SshHost {
            name: " box ".into(),
            host: "box.lan".into(),
            user: Some(" ".into()),
            identity_file: Some("~/.ssh/id_ed25519".into()),
            multiplexer: Some(Multiplexer::Tmux),
            tags: vec![" pi ".into(), "".into()],
            ..Default::default()
        };
        let host = from_wire(wire);
        assert_eq!((host.name.as_str(), host.user.as_deref()), ("box", None));
        assert_eq!((host.tags.as_slice(), host.multiplexer), (&["pi".to_owned()][..], Some(MultiplexerKind::Tmux)));
        assert_eq!(to_wire(&host, HostOrigin::Redshell).identity_file.as_deref(), Some("~/.ssh/id_ed25519"));
    }
}
