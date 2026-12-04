//! SSH hosts in the form the server's hosts API carries them
//! ([`redshell_protocol::SshHost`]): the server lists its hosts this way,
//! and the desktop sends one of its own.

use std::path::PathBuf;

use redshell_protocol::{self as wire, HostOrigin, Multiplexer};

use super::{ForwardKind, MultiplexerKind, PortForward, SshHost};

/// `host` as the hosts API carries it; `origin` says where it is kept.
pub fn to_wire(host: &SshHost, origin: HostOrigin) -> wire::SshHost {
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

    #[test]
    fn hosts_survive_the_round_trip() {
        let host = SshHost {
            name: "pi".into(),
            host: "pi.lan".into(),
            user: Some("me".into()),
            port: Some(2222),
            identity_file: Some(PathBuf::from("/keys/pi")),
            multiplexer: Some(MultiplexerKind::Tmux),
            forwards: vec![PortForward { kind: ForwardKind::Dynamic, bind_port: 1080, ..Default::default() }],
            tags: vec!["home".into()],
            ..Default::default()
        };
        assert_eq!(from_wire(to_wire(&host, HostOrigin::Redshell)), host);
    }

    #[test]
    fn incoming_hosts_are_trimmed() {
        let host = wire::SshHost {
            name: " pi ".into(),
            host: "pi.lan ".into(),
            user: Some("  ".into()),
            tags: vec![" home ".into(), "".into()],
            ..Default::default()
        };
        let host = from_wire(host);
        assert_eq!((host.name.as_str(), host.host.as_str(), host.user), ("pi", "pi.lan", None));
        assert_eq!(host.tags, ["home"]);
    }
}
