//! The server's SSH hosts as the hosts API sees them: the `[[ssh.hosts]]`
//! entries of its `config.toml` and the hosts of the server user's
//! `~/.ssh/config`, and the checks a host passes before it is saved. The
//! conversion from and to the wire type is shared with the desktop
//! ([`redshell_core::settings::ssh_wire`]).
//!
//! The checks are the ones the desktop's host editor makes, from
//! [`redshell_core::settings::ssh`]. A host only in `~/.ssh/config` is
//! saved under its own name, as an entry holding the fields that differ
//! from the file, which ssh layers over it.

use redshell_core::settings::ssh::{self, Replacing};
pub use redshell_core::settings::ssh_wire::from_wire;
use redshell_core::settings::ssh_wire::to_wire;
use redshell_core::settings::{SshHost, SshSettings};
use redshell_protocol::{self as wire, HostOrigin};
use redshell_remote::ssh_config;

/// Why a host cannot be saved or removed; the message is for the user.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HostError {
    /// It breaks a rule every host follows.
    #[error(transparent)]
    Invalid(#[from] ssh::HostError),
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
        let replacing = match (&imported, index) {
            (Some(base), _) => Replacing::Imported(base),
            (None, Some(i)) => Replacing::Saved(&self.ssh.hosts[i].name),
            (None, None) => Replacing::Nothing,
        };
        if let Some(error) = ssh::validate(&host, replacing, &self.ssh.hosts, &self.aliases).into_iter().next() {
            return Err(error.into());
        }
        let entry = match &imported {
            Some(base) => ssh::imported_entry(base, host.clone()),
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
}

#[cfg(test)]
mod tests {
    use redshell_core::settings::{ForwardKind, PortForward};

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
        assert_eq!(refused(host("a", "x")), ssh::HostError::NameTaken.into());
        assert_eq!(refused(host("-oProxyCommand=x", "x")), ssh::HostError::NameStartsWithDash.into());
        assert_eq!(refused(host("b", "")), ssh::HostError::AddressMissing.into());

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
        assert_eq!(
            book.save(Some("pi"), host("pie", "pi.lan")).unwrap_err(),
            ssh::HostError::NameOfImportedHost.into()
        );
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
        assert_eq!(book.save(None, bad), Err(ssh::HostError::StartupStartsWithDash.into()));
        let mut bad = host("box", "box.example");
        bad.forwards = vec![PortForward { bind_port: 8080, ..Default::default() }];
        let missing = ssh::HostError::Forward(0, ssh::ForwardError::TargetMissing);
        assert_eq!(book.save(None, bad).unwrap_err().to_string(), format!("{missing}"));
        let mut good = host("box", "box.example");
        good.startup_command = Some("cd /srv && ls".into());
        good.forwards = vec![PortForward { kind: ForwardKind::Dynamic, bind_port: 1080, ..Default::default() }];
        assert!(book.save(None, good).is_ok());
    }
}
