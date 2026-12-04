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

/// Why a host can't be saved, reported next to the field it concerns.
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
    UnbalancedQuotes,
    /// ssh would read a command starting with `-` as its own options.
    StartupStartsWithDash,
    StartupUnbalancedQuotes,
    StartupHasControlChars,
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
    /// An address starting with `-`, or holding spaces, slashes or control characters.
    BadAddress(ForwardField),
}

impl ForwardError {
    pub fn field(self) -> ForwardField {
        match self {
            Self::BadBindPort | Self::BindTaken => ForwardField::BindPort,
            Self::TargetMissing => ForwardField::TargetHost,
            Self::BadTargetPort => ForwardField::TargetPort,
            Self::BadAddress(field) => field,
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::BadBindPort | Self::BadTargetPort => "Enter a port from 1 to 65535.",
            Self::BindTaken => "Another forward of this host already listens there.",
            Self::TargetMissing => "Enter the host connections go to.",
            Self::BadAddress(_) => "Enter a host name or an IP address.",
        }
    }
}

impl HostError {
    pub fn place(self) -> Place {
        let field = match self {
            Self::NameMissing
            | Self::NameTaken
            | Self::NameStartsWithDash
            | Self::NameHasControlChars
            | Self::NameOfImportedHost => Field::Name,
            Self::AddressMissing | Self::AddressStartsWithDash => Field::Address,
            Self::BadPort => Field::Port,
            Self::UnbalancedQuotes => Field::ExtraArgs,
            Self::StartupStartsWithDash | Self::StartupUnbalancedQuotes | Self::StartupHasControlChars => {
                Field::StartupCommand
            }
            Self::Forward(index, error) => return Place::Forward(index, error.field()),
        };
        Place::Field(field)
    }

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
            Self::UnbalancedQuotes | Self::StartupUnbalancedQuotes => "Close the quotes.",
            Self::StartupStartsWithDash => "A startup command can't start with “-”.",
            Self::StartupHasControlChars => "A startup command can't contain control characters.",
            Self::Forward(_, error) => error.message(),
        }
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

    /// The forward the form describes (a SOCKS proxy without a target), and
    /// what is wrong with it.
    pub fn parse(&self) -> (PortForward, Vec<ForwardError>) {
        let value = |field| self.get(field).trim();
        let optional = |field| Some(value(field).to_owned()).filter(|v| !v.is_empty());
        let port = |field| value(field).parse::<u16>().ok().filter(|p| *p > 0);
        let targeted = self.kind != ForwardKind::Dynamic;
        let mut errors = Vec::new();
        for field in [ForwardField::BindAddress, ForwardField::TargetHost].into_iter().filter(|f| f.applies(self.kind))
        {
            if !value(field).is_empty() && !is_address(value(field)) {
                errors.push(ForwardError::BadAddress(field));
            }
        }
        let bind_port = port(ForwardField::BindPort);
        if bind_port.is_none() {
            errors.push(ForwardError::BadBindPort);
        }
        if targeted && value(ForwardField::TargetHost).is_empty() {
            errors.push(ForwardError::TargetMissing);
        }
        let target_port = port(ForwardField::TargetPort).filter(|_| targeted);
        if targeted && target_port.is_none() {
            errors.push(ForwardError::BadTargetPort);
        }
        let forward = PortForward {
            kind: self.kind,
            bind_address: optional(ForwardField::BindAddress),
            bind_port: bind_port.unwrap_or_default(),
            target_host: optional(ForwardField::TargetHost).filter(|_| targeted),
            target_port,
            label: optional(ForwardField::Label),
            auto_start: self.auto_start,
        };
        (forward, errors)
    }
}

/// Whether ssh can take `address` as a host in a forwarding specification:
/// not an option, and no spaces, slashes or control characters.
fn is_address(address: &str) -> bool {
    !address.starts_with('-') && !address.chars().any(|c| c.is_whitespace() || c.is_control() || c == '/')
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

    /// The host the form describes, with what didn't parse (a port,
    /// arguments, forwards) left unset and reported.
    fn parse(&self) -> (SshHost, Vec<HostError>) {
        let value = |field| self.get(field).trim();
        let optional = |field| Some(value(field).to_owned()).filter(|v| !v.is_empty());
        let port = match value(Field::Port) {
            "" => Ok(None),
            port => port.parse::<u16>().ok().filter(|p| *p > 0).map(Some).ok_or(HostError::BadPort),
        };
        let extra_args = shlex::split(value(Field::ExtraArgs)).ok_or(HostError::UnbalancedQuotes);
        let mut errors: Vec<HostError> =
            [port.err(), extra_args.as_ref().err().copied()].into_iter().flatten().collect();
        let startup = value(Field::StartupCommand);
        errors.extend(startup_error(startup));
        let (forwards, forward_errors) = parse_forwards(&self.forwards);
        errors.extend(forward_errors);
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
            forwards,
        };
        (host, errors)
    }
}

/// What is wrong with a startup command: ssh must not take it for options,
/// and the shell must see it end where RedShell appends to it.
fn startup_error(command: &str) -> Option<HostError> {
    if command.starts_with('-') {
        Some(HostError::StartupStartsWithDash)
    } else if command.chars().any(|c| c.is_control() && c != '\t') {
        Some(HostError::StartupHasControlChars)
    } else if shlex::split(command).is_none() {
        Some(HostError::StartupUnbalancedQuotes)
    } else {
        None
    }
}

/// The forwards of `forms` and what is wrong with each, including two
/// listening on the same address and port.
pub fn parse_forwards(forms: &[ForwardForm]) -> (Vec<PortForward>, Vec<HostError>) {
    let mut forwards: Vec<PortForward> = Vec::new();
    let mut errors = Vec::new();
    for (index, form) in forms.iter().enumerate() {
        let (forward, problems) = form.parse();
        let listens_where = |f: &PortForward| (f.kind == ForwardKind::Remote, f.bind_address.clone(), f.bind_port);
        let taken = problems.is_empty() && forwards.iter().any(|f| listens_where(f) == listens_where(&forward));
        errors.extend(
            problems.into_iter().chain(taken.then_some(ForwardError::BindTaken)).map(|e| HostError::Forward(index, e)),
        );
        forwards.push(forward);
    }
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
        let mut errors = self.validate(source, &host);
        errors.extend(parse_errors);
        if errors.is_empty() { Ok(host) } else { Err(errors) }
    }

    /// What is wrong with `host` taking the place of `source`.
    fn validate(&self, source: &Source, host: &SshHost) -> Vec<HostError> {
        let (name, address) = (host.name.as_str(), host.host.as_str());
        let original = match source {
            Source::Saved(name) => Some(name.as_str()),
            _ => None,
        };
        let name_error = if name.is_empty() {
            Some(HostError::NameMissing)
        } else if matches!(source, Source::Imported(h) if h.name != name) {
            Some(HostError::NameOfImportedHost)
        } else if name.starts_with('-') {
            Some(HostError::NameStartsWithDash)
        } else if name.chars().any(char::is_control) {
            Some(HostError::NameHasControlChars)
        } else if self.saved.iter().any(|h| h.name == name && Some(name) != original) {
            Some(HostError::NameTaken)
        } else {
            None
        };
        let address_error = if address.starts_with('-') {
            Some(HostError::AddressStartsWithDash)
        } else if address.is_empty() && self.alias(name).is_none() {
            Some(HostError::AddressMissing)
        } else {
            None
        };
        name_error.into_iter().chain(address_error).collect()
    }

    /// What is written for `host` saved over `source`: an imported host
    /// keeps only the fields that differ from `~/.ssh/config`.
    fn entry(source: &Source, host: SshHost) -> SshHost {
        let Source::Imported(base) = source else { return host };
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

    /// The errors of a host with just `forward`, from the form.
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
    fn forwards_need_ports_a_target_and_plain_addresses() {
        use ForwardError::*;
        use ForwardField::*;
        let local = |fields: &[(ForwardField, &str)]| forward_form(ForwardKind::Local, fields);
        let good = [(BindPort, "8080"), (TargetHost, "db"), (TargetPort, "5432")];
        assert!(forward_errors(&[local(&good)]).is_empty());
        let missing = forward_errors(&[local(&[(BindPort, "0")])]);
        assert_eq!(missing, [BadBindPort, TargetMissing, BadTargetPort].map(|e| HostError::Forward(0, e)));
        assert_eq!(
            missing.iter().map(|e| e.place()).collect::<Vec<_>>(),
            [Place::Forward(0, BindPort), Place::Forward(0, TargetHost), Place::Forward(0, TargetPort)]
        );
        for (field, address) in [(BindAddress, "-oProxyCommand=x"), (TargetHost, "a b"), (TargetHost, "a/b")] {
            let mut bad = local(&good);
            bad.set(field, address);
            assert_eq!(forward_errors(&[bad]), [HostError::Forward(0, BadAddress(field))], "{address}");
        }
        // A SOCKS proxy needs only its port, and keeps no target.
        let socks = forward_form(ForwardKind::Dynamic, &[(BindPort, "1080"), (TargetHost, "-x"), (TargetPort, "x")]);
        assert!(forward_errors(std::slice::from_ref(&socks)).is_empty());
        assert_eq!(socks.parse().0.target_host, None);
    }

    #[test]
    fn two_forwards_cant_listen_on_the_same_port() {
        use ForwardField::*;
        let socks = forward_form(ForwardKind::Dynamic, &[(BindPort, "1080")]);
        let remote =
            forward_form(ForwardKind::Remote, &[(BindPort, "1080"), (TargetHost, "localhost"), (TargetPort, "80")]);
        assert!(forward_errors(&[socks.clone(), remote]).is_empty(), "a remote port is on the host");
        assert_eq!(forward_errors(&[socks.clone(), socks]), [HostError::Forward(1, ForwardError::BindTaken)]);
    }

    #[test]
    fn startup_commands_cant_pass_for_options() {
        for (command, error) in [
            ("-oProxyCommand=x", Some(HostError::StartupStartsWithDash)),
            ("echo 'open", Some(HostError::StartupUnbalancedQuotes)),
            ("ls\u{1b}", Some(HostError::StartupHasControlChars)),
            ("cd /srv && htop  # go", None),
        ] {
            let mut f = form("a", "a.example");
            f.set(Field::StartupCommand, command);
            assert_eq!(errors(&Source::New, &f), error.into_iter().collect::<Vec<_>>(), "{command}");
        }
    }

    #[test]
    fn names_must_be_given_unique_and_safe() {
        let new = Source::New;
        assert_eq!(errors(&new, &form("", "a.example")), [HostError::NameMissing]);
        assert_eq!(errors(&new, &form("web", "a.example")), [HostError::NameTaken]);
        assert_eq!(errors(&new, &form("-oProxyCommand=x", "a.example")), [HostError::NameStartsWithDash]);
        assert_eq!(errors(&new, &form("a\nb", "a.example")), [HostError::NameHasControlChars]);
        // A host keeps its own name, and may take one nobody else has.
        assert!(errors(&Source::Saved("web".into()), &form("web", "w.example")).is_empty());
        assert!(errors(&Source::Saved("web".into()), &form("www", "w.example")).is_empty());
        assert_eq!(errors(&Source::Saved("web".into()), &form("db", "w.example")), [HostError::NameTaken]);
    }

    #[test]
    fn addresses_ports_and_arguments_are_checked() {
        let new = Source::New;
        assert_eq!(errors(&new, &form("a", "")), [HostError::AddressMissing]);
        assert_eq!(errors(&new, &form("a", "-oProxyCommand=x")), [HostError::AddressStartsWithDash]);
        // A config alias needs no address: ssh resolves it.
        assert!(errors(&new, &form("box", "")).is_empty());
        for (port, ok) in [("22", true), ("65535", true), ("0", false), ("65536", false), ("ssh", false)] {
            let mut f = form("a", "a.example");
            f.set(Field::Port, port);
            assert_eq!(errors(&new, &f).is_empty(), ok, "{port}");
        }
        let mut f = form("", "a.example");
        f.set(Field::Port, "0");
        f.set(Field::ExtraArgs, "-o 'open");
        let found = errors(&new, &f);
        assert_eq!(found, [HostError::NameMissing, HostError::BadPort, HostError::UnbalancedQuotes]);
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
        assert_eq!(errors(&source, &f), [HostError::NameOfImportedHost]);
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
