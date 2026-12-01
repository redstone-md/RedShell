//! Multiplexer sessions encoded in tab profile ids.
//!
//! A tab attached to a tmux or screen session stores that session in its
//! profile id, so a restored tab can find the same session again. Both id
//! formats are built and parsed here and nowhere else.
//!
//! Targets are `local`, `wsl`, `wsl:<distribution>` or `ssh:<host>`; a host
//! alias containing `:` cannot be told apart from the session name and is not
//! supported. Bare `wsl` (the default distribution, and every WSL id written
//! by 0.0.1) runs in the distribution set in `multiplexer.wsl_distribution`;
//! a bare-`wsl` screen session named `tmux:…` or `screen:…` would read as a
//! distribution and is not supported either (tmux names cannot hold `:`).

use std::fmt;

use redshell_core::settings::{MultiplexerKind, MultiplexerSettings};

use crate::mux::{MuxClient, MuxTarget};
use crate::ssh::SshProvider;

/// Prefix of the session names RedShell makes up itself
/// (`multiplexer.auto_attach_local` tabs, new native sessions).
pub const GENERATED_SESSION_PREFIX: &str = "redshell-";

const MUX_PREFIX: &str = "mux:";
const NATIVE_PREFIX: &str = "tmux-native:";

/// Splits `<target>:<rest>`, where the target may itself be `ssh:<host>`.
fn split_target(s: &str) -> Option<(&str, &str)> {
    let skip = if s.starts_with("ssh:") { "ssh:".len() } else { 0 };
    let end = skip + s[skip..].find(':')?;
    Some((&s[..end], &s[end + 1..])).filter(|(target, _)| target.len() > skip)
}

/// Splits `wsl:<distribution>:<program>:<session>` after the distribution;
/// `None` for every other form, including bare `wsl:<program>:<session>`.
fn split_wsl_distribution(s: &str) -> Option<(&str, &str)> {
    let (distribution, rest) = s.strip_prefix("wsl:")?.split_once(':')?;
    kind_of(rest.split_once(':')?.0)?;
    (!distribution.is_empty()).then(|| (&s[.."wsl:".len() + distribution.len()], rest))
}

/// The multiplexer named `program` in an id.
fn kind_of(program: &str) -> Option<MultiplexerKind> {
    match program {
        "tmux" => Some(MultiplexerKind::Tmux),
        "screen" => Some(MultiplexerKind::Screen),
        _ => None,
    }
}

/// A session attached through a terminal client (`mux:<target>:<program>:<session>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MuxRef {
    /// `local`, `wsl`, `wsl:<distribution>` or `ssh:<host>`.
    pub target: String,
    pub kind: MultiplexerKind,
    pub session: String,
}

impl MuxRef {
    pub fn parse(id: &str) -> Option<Self> {
        let body = id.strip_prefix(MUX_PREFIX)?;
        let (target, rest) = split_wsl_distribution(body).or_else(|| split_target(body))?;
        let (program, session) = rest.split_once(':')?;
        let kind = kind_of(program)?;
        (!session.is_empty()).then(|| Self { target: target.to_owned(), kind, session: session.to_owned() })
    }

    /// `true` for sessions RedShell named itself: recreating one of those
    /// cannot clash with a session the user created.
    pub fn is_generated(&self) -> bool {
        self.session.starts_with(GENERATED_SESSION_PREFIX)
    }

    /// A client for the target this session lives on, or `None` when its
    /// SSH host is no longer configured.
    pub fn client(&self, settings: &MultiplexerSettings, ssh: &SshProvider) -> Option<MuxClient> {
        let target = MuxTarget::from_id_part(&self.target, settings, ssh)?;
        Some(MuxClient::new(target, self.kind))
    }
}

impl fmt::Display for MuxRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let program = match self.kind {
            MultiplexerKind::Tmux => "tmux",
            MultiplexerKind::Screen => "screen",
        };
        write!(f, "{MUX_PREFIX}{}:{program}:{}", self.target, self.session)
    }
}

/// A tmux session attached in control mode (`tmux-native:<key>:<session>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NativeRef {
    /// `local` or `ssh:<host>`.
    pub key: String,
    pub session: String,
}

impl NativeRef {
    pub fn parse(id: &str) -> Option<Self> {
        let (key, session) = split_target(id.strip_prefix(NATIVE_PREFIX)?)?;
        (!session.is_empty()).then(|| Self { key: key.to_owned(), session: session.to_owned() })
    }
}

impl fmt::Display for NativeRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{NATIVE_PREFIX}{}:{}", self.key, self.session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mux(target: &str, kind: MultiplexerKind, session: &str) -> MuxRef {
        MuxRef { target: target.into(), kind, session: session.into() }
    }

    #[test]
    fn mux_ids_round_trip() {
        for r in [
            mux("local", MultiplexerKind::Tmux, "work"),
            mux("wsl", MultiplexerKind::Screen, "a b"),
            mux("wsl:Ubuntu-22.04", MultiplexerKind::Tmux, "main"),
            mux("wsl:tmux", MultiplexerKind::Tmux, "x:y"),
            mux("ssh:prod box", MultiplexerKind::Tmux, "main"),
            mux("ssh:box", MultiplexerKind::Screen, "x:y:z"),
        ] {
            assert_eq!(MuxRef::parse(&r.to_string()), Some(r));
        }
        assert_eq!(mux("local", MultiplexerKind::Tmux, "work").to_string(), "mux:local:tmux:work");
    }

    #[test]
    fn native_ids_round_trip() {
        for r in [
            NativeRef { key: "local".into(), session: "work".into() },
            NativeRef { key: "ssh:box".into(), session: "a b".into() },
        ] {
            assert_eq!(NativeRef::parse(&r.to_string()), Some(r));
        }
        // The format written by RedShell 0.0.2.
        let old = NativeRef::parse("tmux-native:ssh:box:main").unwrap();
        assert_eq!((old.key.as_str(), old.session.as_str()), ("ssh:box", "main"));
    }

    #[test]
    fn rejects_other_ids() {
        for id in ["shell:bash", "ssh:box", "mux:local:tmux:", "mux:local:zellij:a", "mux:ssh::tmux:a", "mux:local"] {
            assert_eq!(MuxRef::parse(id), None, "{id}");
        }
        for id in ["tmux-native:local:", "tmux-native:local", "tmux-native:ssh:box", "mux:local:tmux:a"] {
            assert_eq!(NativeRef::parse(id), None, "{id}");
        }
    }

    #[test]
    fn generated_names() {
        assert!(mux("local", MultiplexerKind::Tmux, "redshell-1a2b3c").is_generated());
        assert!(!mux("local", MultiplexerKind::Tmux, "work").is_generated());
    }
}
