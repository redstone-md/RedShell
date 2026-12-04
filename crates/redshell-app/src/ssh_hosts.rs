//! Every change to the saved SSH hosts goes through here: saving one (new
//! or edited), renaming, duplicating and deleting it, and the checks a host
//! has to pass first. A host's password in the keychain follows it: it is
//! renamed and deleted with the host, and never copied.
//!
//! A host only listed in `~/.ssh/config` is never copied whole: saving it
//! writes a `[[ssh.hosts]]` entry of the same name holding just the fields
//! the user changed, which ssh then layers over the file's own entry.

use std::path::PathBuf;

use gpui::{App, AppContext as _};
use redshell_core::settings::ssh::{self, ForwardError, Replacing};
use redshell_core::settings::{ForwardKind, MultiplexerKind, PortForward, SshHost};
use redshell_remote::ssh_config;
use zeroize::Zeroizing;

use crate::state::{AppState, update_settings};

/// A text field of the host form, in form order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Address,
    Port,
    User,
    JumpHost,
    KeyFile,
    Group,
    Tags,
    AttachSession,
    StartupCommand,
    ExtraArgs,
}

impl Field {
    pub const ALL: [Field; 11] = [
        Field::Name,
        Field::Address,
        Field::Port,
        Field::User,
        Field::JumpHost,
        Field::KeyFile,
        Field::Group,
        Field::Tags,
        Field::AttachSession,
        Field::StartupCommand,
        Field::ExtraArgs,
    ];
}

/// A text field of one port forward in the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardField {
    BindAddress,
    BindPort,
    TargetHost,
    TargetPort,
    Label,
}

impl ForwardField {
    pub const ALL: [ForwardField; 5] = [
        ForwardField::BindAddress,
        ForwardField::BindPort,
        ForwardField::TargetHost,
        ForwardField::TargetPort,
        ForwardField::Label,
    ];

    /// Whether a forward of `kind` has this field (a SOCKS proxy has no target).
    pub fn applies(self, kind: ForwardKind) -> bool {
        kind != ForwardKind::Dynamic || !matches!(self, Self::TargetHost | Self::TargetPort)
    }
}

/// Where in the form an error belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Field(Field),
    /// A field of the forward at this index.
    Forward(usize, ForwardField),
}

/// Why the form can't be saved: a rule every host follows (see
/// [`redshell_core::settings::ssh`]), or text the form can't read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostError {
    Rule(ssh::HostError),
    /// The extra arguments don't split like a shell command line.
    UnbalancedQuotes,
}

impl HostError {
    pub fn place(self) -> Place {
        use ssh::HostError as Rule;
        let field = match self {
            Self::UnbalancedQuotes => Field::ExtraArgs,
            Self::Rule(rule) => match rule {
                Rule::NameMissing
                | Rule::NameTaken
                | Rule::NameStartsWithDash
                | Rule::NameHasControlChars
                | Rule::NameOfImportedHost => Field::Name,
                Rule::AddressMissing | Rule::AddressStartsWithDash => Field::Address,
                Rule::BadPort => Field::Port,
                Rule::StartupStartsWithDash | Rule::StartupUnbalancedQuotes | Rule::StartupHasControlChars => {
                    Field::StartupCommand
                }
                Rule::Forward(index, error) => return Place::Forward(index, forward_field(error)),
            },
        };
        Place::Field(field)
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::Rule(rule) => rule.message(),
            Self::UnbalancedQuotes => "Close the quotes.",
        }
    }
}

/// The field of a forward an error is about.
fn forward_field(error: ForwardError) -> ForwardField {
    match error {
        ForwardError::BadBindPort | ForwardError::BindTaken => ForwardField::BindPort,
        ForwardError::TargetMissing => ForwardField::TargetHost,
        ForwardError::BadTargetPort => ForwardField::TargetPort,
        ForwardError::BadBindAddress => ForwardField::BindAddress,
        ForwardError::BadTargetAddress => ForwardField::TargetHost,
    }
}

/// One port forward of the form, as text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ForwardForm {
    pub kind: ForwardKind,
    text: [String; ForwardField::ALL.len()],
    pub auto_start: bool,
}

impl ForwardForm {
    pub fn get(&self, field: ForwardField) -> &str {
        &self.text[field as usize]
    }

    pub fn set(&mut self, field: ForwardField, value: impl Into<String>) {
        self.text[field as usize] = value.into();
    }

    pub fn from_forward(forward: &PortForward) -> Self {
        let mut form = Self { kind: forward.kind, auto_start: forward.auto_start, ..Default::default() };
        let text = |v: &Option<String>| v.clone().unwrap_or_default();
        form.set(ForwardField::BindAddress, text(&forward.bind_address));
        form.set(
            ForwardField::BindPort,
            Some(forward.bind_port).filter(|p| *p > 0).map(|p| p.to_string()).unwrap_or_default(),
        );
        form.set(ForwardField::TargetHost, text(&forward.target_host));
        form.set(ForwardField::TargetPort, forward.target_port.map(|p| p.to_string()).unwrap_or_default());
        form.set(ForwardField::Label, text(&forward.label));
        form
    }

    /// The forward the form describes (a SOCKS proxy without a target). A
    /// port that doesn't read as one is left unset (0 for the listening
    /// port), which the rules then refuse.
    pub fn parse(&self) -> PortForward {
        let value = |field| self.get(field).trim();
        let optional = |field| Some(value(field).to_owned()).filter(|v| !v.is_empty());
        let port = |field| value(field).parse::<u16>().ok();
        let targeted = self.kind != ForwardKind::Dynamic;
        PortForward {
            kind: self.kind,
            bind_address: optional(ForwardField::BindAddress),
            bind_port: port(ForwardField::BindPort).unwrap_or_default(),
            target_host: optional(ForwardField::TargetHost).filter(|_| targeted),
            target_port: port(ForwardField::TargetPort).filter(|_| targeted),
            label: optional(ForwardField::Label),
            auto_start: self.auto_start,
        }
    }
}

/// The host form as text, one string per [`Field`], plus the choices that
/// are not text and the port forwards.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostForm {
    text: [String; Field::ALL.len()],
    pub multiplexer: Option<MultiplexerKind>,
    pub forward_agent: bool,
    pub forwards: Vec<ForwardForm>,
}

impl HostForm {
    pub fn get(&self, field: Field) -> &str {
        &self.text[field as usize]
    }

    pub fn set(&mut self, field: Field, value: impl Into<String>) {
        self.text[field as usize] = value.into();
    }

    pub fn from_host(host: &SshHost) -> Self {
        let mut form = Self {
            multiplexer: host.multiplexer,
            forward_agent: host.forward_agent,
            forwards: host.forwards.iter().map(ForwardForm::from_forward).collect(),
            ..Default::default()
        };
        let text = |v: &Option<String>| v.clone().unwrap_or_default();
        form.set(Field::Name, &host.name);
        form.set(Field::Address, &host.host);
        form.set(Field::Port, host.port.map(|p| p.to_string()).unwrap_or_default());
        form.set(Field::User, text(&host.user));
        form.set(Field::KeyFile, host.identity_file.as_ref().map(|p| p.display().to_string()).unwrap_or_default());
        form.set(Field::JumpHost, text(&host.jump_host));
        form.set(Field::Group, text(&host.group));
        form.set(Field::AttachSession, text(&host.attach_session));
        form.set(Field::StartupCommand, text(&host.startup_command));
        form.set(Field::ExtraArgs, shlex::try_join(host.extra_args.iter().map(String::as_str)).unwrap_or_default());
        form.set(Field::Tags, host.tags.join(", "));
        form
    }

    /// The host the form describes, with the text it can't read (a port,
    /// arguments) left unset and reported.
    fn parse(&self) -> (SshHost, Vec<HostError>) {
        let value = |field| self.get(field).trim();
        let optional = |field| Some(value(field).to_owned()).filter(|v| !v.is_empty());
        let port = match value(Field::Port) {
            "" => Ok(None),
            port => port.parse::<u16>().map(Some).map_err(|_| HostError::Rule(ssh::HostError::BadPort)),
        };
        let extra_args = shlex::split(value(Field::ExtraArgs)).ok_or(HostError::UnbalancedQuotes);
        let errors = [port.err(), extra_args.as_ref().err().copied()].into_iter().flatten().collect();
        let host = SshHost {
            name: value(Field::Name).to_owned(),
            host: value(Field::Address).to_owned(),
            user: optional(Field::User),
            port: port.unwrap_or_default(),
            identity_file: optional(Field::KeyFile).map(PathBuf::from),
            jump_host: optional(Field::JumpHost),
            extra_args: extra_args.unwrap_or_default(),
            multiplexer: self.multiplexer,
            attach_session: optional(Field::AttachSession),
            group: optional(Field::Group),
            tags: value(Field::Tags).split(',').map(str::trim).filter(|t| !t.is_empty()).map(Into::into).collect(),
            forward_agent: self.forward_agent,
            startup_command: optional(Field::StartupCommand),
            forwards: self.forwards.iter().map(ForwardForm::parse).collect(),
        };
        (host, errors)
    }
}

/// The forwards of `forms` and what is wrong with each, including two
/// listening on the same address and port.
pub fn parse_forwards(forms: &[ForwardForm]) -> (Vec<PortForward>, Vec<HostError>) {
    let forwards: Vec<PortForward> = forms.iter().map(ForwardForm::parse).collect();
    let errors = ssh::forward_errors(&forwards).into_iter().map(HostError::Rule).collect();
    (forwards, errors)
}

/// Where the host being edited comes from.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    New,
    /// A `[[ssh.hosts]]` entry, by its saved name.
    Saved(String),
    /// A host only in `~/.ssh/config`, as read from it.
    Imported(Box<SshHost>),
}

/// The saved hosts and the `~/.ssh/config` aliases, read once when a host
/// is about to be edited.
#[derive(Debug, Clone, Default)]
pub struct HostBook {
    saved: Vec<SshHost>,
    /// `~/.ssh/config` entries, with what RedShell reads of them.
    aliases: Vec<SshHost>,
}

impl HostBook {
    pub fn load(cx: &App) -> Self {
        let ssh = &cx.global::<AppState>().settings.ssh;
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
        Self { saved: ssh.hosts.clone(), aliases }
    }

    /// Where the host `name` lives: its own entry, else `~/.ssh/config`.
    pub fn source(&self, name: &str) -> Option<Source> {
        if self.saved.iter().any(|h| h.name == name) {
            return Some(Source::Saved(name.to_owned()));
        }
        self.alias(name).map(|a| Source::Imported(Box::new(a.clone())))
    }

    /// The `~/.ssh/config` entry `name`.
    pub fn alias(&self, name: &str) -> Option<&SshHost> {
        self.aliases.iter().find(|a| a.name == name)
    }

    /// What editing `source` starts from.
    pub fn host(&self, source: &Source) -> SshHost {
        match source {
            Source::New => SshHost::default(),
            Source::Saved(name) => self.saved.iter().find(|h| h.name == *name).cloned().unwrap_or_default(),
            Source::Imported(host) => (**host).clone(),
        }
    }

    /// Host `name` as ssh connects to it: an entry saved over a
    /// `~/.ssh/config` host is laid over the file's.
    pub fn resolved(&self, name: &str) -> Option<SshHost> {
        let source = self.source(name)?;
        Some(match (&source, self.alias(name)) {
            (Source::Saved(_), Some(base)) => ssh::layered(base, &self.host(&source)),
            _ => self.host(&source),
        })
    }

    /// The groups hosts are in, in the order they first appear.
    pub fn groups(&self) -> Vec<String> {
        let mut groups: Vec<String> = Vec::new();
        for group in self.saved.iter().filter_map(|h| h.group.clone()) {
            if !groups.contains(&group) {
                groups.push(group);
            }
        }
        groups
    }

    /// The host `form` describes, if it can replace `source`.
    pub fn check(&self, source: &Source, form: &HostForm) -> Result<SshHost, Vec<HostError>> {
        let (host, parse_errors) = form.parse();
        let replacing = match source {
            Source::New => Replacing::Nothing,
            Source::Saved(name) => Replacing::Saved(name),
            Source::Imported(base) => Replacing::Imported(base),
        };
        let mut errors: Vec<HostError> =
            ssh::validate(&host, replacing, &self.saved, &self.aliases).into_iter().map(HostError::Rule).collect();
        errors.extend(parse_errors);
        if errors.is_empty() { Ok(host) } else { Err(errors) }
    }

    /// What is written for `host` saved over `source`: an imported host
    /// keeps only the fields that differ from `~/.ssh/config`.
    fn entry(source: &Source, host: SshHost) -> SshHost {
        match source {
            Source::Imported(base) => ssh::imported_entry(base, host),
            Source::New | Source::Saved(_) => host,
        }
    }

    /// The name of a copy of `name` no other host has: "X copy", "X copy 2"…
    fn copy_name(&self, name: &str) -> String {
        let taken = |candidate: &str| self.saved.iter().chain(&self.aliases).any(|h| h.name == candidate);
        (1..)
            .map(|n| if n == 1 { format!("{name} copy") } else { format!("{name} copy {n}") })
            .find(|candidate| !taken(candidate))
            .unwrap_or_default()
    }
}

/// What saving a host does to its password in the keychain.
#[derive(Default)]
pub enum PasswordChange {
    #[default]
    Keep,
    Set(Zeroizing<String>),
    Remove,
}

/// Saves `form` over `source` and returns the name it was saved under.
/// A renamed host's saved password follows it, then `password` applies.
pub fn save(
    cx: &mut App,
    book: &HostBook,
    source: &Source,
    form: &HostForm,
    password: PasswordChange,
) -> Result<String, Vec<HostError>> {
    let entry = HostBook::entry(source, book.check(source, form)?);
    let name = entry.name.clone();
    let renamed = match source {
        Source::Saved(original) => {
            update_settings(cx, |s| replace(&mut s.ssh.hosts, original, entry));
            Some(original.clone()).filter(|original| *original != name)
        }
        Source::New | Source::Imported(_) => {
            update_settings(cx, |s| s.ssh.hosts.push(entry));
            None
        }
    };
    if renamed.is_some() || !matches!(password, PasswordChange::Keep) {
        let (secrets, name) = (cx.global::<AppState>().secrets.clone(), name.clone());
        // One task, in order: a rename must not move the old password over a new one.
        cx.background_spawn(async move {
            if let Some(original) = renamed {
                secrets.rename_host(&original, &name);
            }
            match password {
                PasswordChange::Keep => {}
                PasswordChange::Set(password) => {
                    if let Err(err) = secrets.set_password(&name, &password) {
                        log::warn!("couldn't save the password of {name}: {err:#}");
                    }
                }
                PasswordChange::Remove => secrets.forget_host(&name),
            }
        })
        .detach();
    }
    Ok(name)
}

/// Removes the saved host `name` and its saved password. For a host named
/// after a `~/.ssh/config` alias that resets it to the file's entry, and
/// the password stays: the host is still there under that name.
pub fn delete(cx: &mut App, name: &str) {
    let resets = HostBook::load(cx).alias(name).is_some();
    update_settings(cx, |s| s.ssh.hosts.retain(|h| h.name != name));
    if !resets {
        let (secrets, name) = (cx.global::<AppState>().secrets.clone(), name.to_owned());
        cx.background_spawn(async move { secrets.forget_host(&name) }).detach();
    }
}

/// Gives host `name` the key file `key` unless it has one: a key was just
/// installed on it. A host only in `~/.ssh/config` gets an entry of its own
/// holding just the key file.
pub fn set_key_file_if_empty(cx: &mut App, name: &str, key: PathBuf) {
    match HostBook::load(cx).source(name) {
        Some(Source::Saved(_)) => update_settings(cx, |s| {
            if let Some(host) = s.ssh.hosts.iter_mut().find(|h| h.name == name && h.identity_file.is_none()) {
                host.identity_file = Some(key);
            }
        }),
        Some(Source::Imported(_)) => {
            let entry = SshHost { name: name.to_owned(), identity_file: Some(key), ..Default::default() };
            update_settings(cx, |s| s.ssh.hosts.push(entry));
        }
        Some(Source::New) | None => {}
    }
}

/// Saves a copy of host `name` right after it and returns the copy's name.
/// A copy of a host that ssh resolves by alias gets the alias as its address.
/// Its saved password is not copied, and its forwards don't start with RedShell.
pub fn duplicate(cx: &mut App, name: &str) -> Option<String> {
    let book = HostBook::load(cx);
    let source = book.source(name)?;
    let mut copy = book.host(&source);
    copy.name = book.copy_name(name);
    if copy.host.is_empty() {
        copy.host = name.to_owned();
    }
    // Both would claim the same ports when RedShell starts.
    for forward in &mut copy.forwards {
        forward.auto_start = false;
    }
    let copied = copy.name.clone();
    update_settings(cx, |s| {
        let at = s.ssh.hosts.iter().position(|h| h.name == name).map_or(s.ssh.hosts.len(), |i| i + 1);
        s.ssh.hosts.insert(at, copy);
    });
    Some(copied)
}

fn replace(hosts: &mut [SshHost], name: &str, entry: SshHost) {
    if let Some(host) = hosts.iter_mut().find(|h| h.name == name) {
        *host = entry;
    }
}

/// `items` (each with its group) under their groups: those without one
/// first, then each group in the order it first appears.
pub fn grouped<T>(items: impl IntoIterator<Item = (Option<String>, T)>) -> Vec<(Option<String>, Vec<T>)> {
    let mut groups: Vec<(Option<String>, Vec<T>)> = vec![(None, Vec::new())];
    for (group, item) in items {
        match groups.iter_mut().find(|(g, _)| *g == group) {
            Some((_, list)) => list.push(item),
            None => groups.push((group, vec![item])),
        }
    }
    groups.retain(|(_, list)| !list.is_empty());
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(name: &str, address: &str) -> SshHost {
        SshHost { name: name.into(), host: address.into(), ..Default::default() }
    }

    fn book() -> HostBook {
        HostBook {
            saved: vec![host("web", "w.example"), host("db", "d.example")],
            aliases: vec![SshHost { user: Some("me".into()), port: Some(2200), ..host("box", "10.0.0.5") }],
        }
    }

    fn form(name: &str, address: &str) -> HostForm {
        HostForm::from_host(&host(name, address))
    }

    #[test]
    fn hosts_resolve_as_ssh_sees_them() {
        let mut book = book();
        assert_eq!(book.resolved("web"), Some(host("web", "w.example")));
        assert_eq!(book.resolved("box"), Some(book.aliases[0].clone()));
        book.saved.push(SshHost { port: Some(22), ..host("box", "") });
        let over = SshHost { user: Some("me".into()), port: Some(22), ..host("box", "10.0.0.5") };
        assert_eq!(book.resolved("box"), Some(over));
        assert_eq!(book.resolved("nowhere"), None);
    }

    fn errors(source: &Source, form: &HostForm) -> Vec<HostError> {
        book().check(source, form).err().unwrap_or_default()
    }

    #[test]
    fn a_form_round_trips_a_host() {
        let host = SshHost {
            name: "prod".into(),
            host: "prod.example".into(),
            user: Some("deploy".into()),
            port: Some(2222),
            identity_file: Some("/home/me/.ssh/id ed25519".into()),
            jump_host: Some("bastion".into()),
            extra_args: vec!["-o".into(), "SetEnv=A=has space".into(), "-A".into()],
            multiplexer: Some(MultiplexerKind::Screen),
            attach_session: Some("main".into()),
            group: Some("Work".into()),
            tags: vec!["eu".into(), "db".into()],
            forward_agent: true,
            startup_command: Some("cd /srv && ls 'my dir'".into()),
            forwards: vec![
                PortForward {
                    bind_address: Some("::1".into()),
                    bind_port: 5433,
                    target_host: Some("db.internal".into()),
                    target_port: Some(5432),
                    label: Some("Postgres".into()),
                    auto_start: true,
                    ..Default::default()
                },
                PortForward { kind: ForwardKind::Dynamic, bind_port: 1080, ..Default::default() },
            ],
        };
        assert_eq!(HostForm::from_host(&host).parse(), (host, Vec::new()));
    }

    /// The errors of a host with `forms` as its forwards, from the form.
    fn forward_errors(forms: &[ForwardForm]) -> Vec<HostError> {
        let mut f = form("a", "a.example");
        f.forwards = forms.to_vec();
        errors(&Source::New, &f)
    }

    fn forward_form(kind: ForwardKind, fields: &[(ForwardField, &str)]) -> ForwardForm {
        let mut form = ForwardForm { kind, ..Default::default() };
        for (field, value) in fields {
            form.set(*field, *value);
        }
        form
    }

    #[test]
    fn forward_errors_point_at_their_fields() {
        use ForwardField::*;
        let local = |fields: &[(ForwardField, &str)]| forward_form(ForwardKind::Local, fields);
        let good = [(BindPort, "8080"), (TargetHost, "db"), (TargetPort, "5432")];
        assert!(forward_errors(&[local(&good)]).is_empty());
        // Ports that don't read as ports are refused like missing ones.
        let unreadable = forward_errors(&[local(&[(BindPort, "http"), (TargetPort, "70000")])]);
        assert_eq!(
            unreadable.iter().map(|e| e.place()).collect::<Vec<_>>(),
            [Place::Forward(0, BindPort), Place::Forward(0, TargetHost), Place::Forward(0, TargetPort)]
        );
        for (field, address) in [(BindAddress, "-oProxyCommand=x"), (TargetHost, "a b")] {
            let mut bad = local(&good);
            bad.set(field, address);
            assert_eq!(
                forward_errors(&[bad]).iter().map(|e| e.place()).collect::<Vec<_>>(),
                [Place::Forward(0, field)]
            );
        }
        let socks = forward_form(ForwardKind::Dynamic, &[(BindPort, "1080"), (TargetHost, "-x"), (TargetPort, "x")]);
        assert!(forward_errors(std::slice::from_ref(&socks)).is_empty());
        assert_eq!(socks.parse().target_host, None, "a SOCKS proxy keeps no target");
        let taken = forward_errors(&[socks.clone(), socks]);
        assert_eq!(taken, [HostError::Rule(ssh::HostError::Forward(1, ForwardError::BindTaken))]);
    }

    #[test]
    fn rule_errors_point_at_their_fields() {
        let new = Source::New;
        assert_eq!(errors(&new, &form("web", "a.example")), [HostError::Rule(ssh::HostError::NameTaken)]);
        let mut f = form("a", "a.example");
        f.set(Field::StartupCommand, "-oProxyCommand=x");
        assert_eq!(
            errors(&new, &f).iter().map(|e| e.place()).collect::<Vec<_>>(),
            [Place::Field(Field::StartupCommand)]
        );
        // A config alias needs no address: ssh resolves it.
        assert!(errors(&new, &form("box", "")).is_empty());
    }

    #[test]
    fn ports_and_arguments_are_read_from_the_form() {
        let new = Source::New;
        for (port, ok) in [("22", true), ("65535", true), ("0", false), ("65536", false), ("ssh", false)] {
            let mut f = form("a", "a.example");
            f.set(Field::Port, port);
            assert_eq!(errors(&new, &f).is_empty(), ok, "{port}");
        }
        let mut f = form("", "a.example");
        f.set(Field::Port, "0");
        f.set(Field::ExtraArgs, "-o 'open");
        let found = errors(&new, &f);
        let rule = HostError::Rule;
        assert_eq!(
            found,
            [rule(ssh::HostError::NameMissing), rule(ssh::HostError::BadPort), HostError::UnbalancedQuotes]
        );
        assert_eq!(
            found.iter().map(|e| e.place()).collect::<Vec<_>>(),
            [Field::Name, Field::Port, Field::ExtraArgs].map(Place::Field)
        );
    }

    #[test]
    fn an_imported_host_saves_only_what_changed() {
        let b = book();
        let source = b.source("box").unwrap();
        let mut f = HostForm::from_host(&b.host(&source));
        assert_eq!(f.get(Field::Address), "10.0.0.5");
        f.set(Field::User, "root");
        f.set(Field::Group, "Lab");
        let entry = HostBook::entry(&source, b.check(&source, &f).unwrap());
        let expected =
            SshHost { name: "box".into(), user: Some("root".into()), group: Some("Lab".into()), ..Default::default() };
        assert_eq!(entry, expected);
        // A changed address is kept; the name stays the alias.
        f.set(Field::Address, "10.0.0.6");
        assert_eq!(HostBook::entry(&source, b.check(&source, &f).unwrap()).host, "10.0.0.6");
        f.set(Field::Name, "lab-box");
        assert_eq!(errors(&source, &f), [HostError::Rule(ssh::HostError::NameOfImportedHost)]);
    }

    #[test]
    fn copies_get_the_next_free_name() {
        let mut b = book();
        assert_eq!(b.copy_name("web"), "web copy");
        b.saved.push(host("web copy", "w.example"));
        b.saved.push(host("web copy 2", "w.example"));
        assert_eq!(b.copy_name("web"), "web copy 3");
    }

    #[test]
    fn ungrouped_items_come_first_then_groups_in_order() {
        let items = [(Some("b"), 1), (None, 2), (Some("a"), 3), (Some("b"), 4)].map(|(g, i)| (g.map(String::from), i));
        let groups = grouped(items);
        assert_eq!(groups, [(None, vec![2]), (Some("b".into()), vec![1, 4]), (Some("a".into()), vec![3])]);
        assert!(grouped(Vec::<(Option<String>, u8)>::new()).is_empty());
    }
}
