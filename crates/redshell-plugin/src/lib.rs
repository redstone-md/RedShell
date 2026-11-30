//! # redshell-plugin
//!
//! Three ways to extend RedShell, all through one [`PluginHost`]:
//!
//! 1. **Rust plugins** implement [`Plugin`] and are registered at startup
//!    (RedShell's own optional features use this path).
//! 2. **Manifest plugins** are a folder with a `plugin.toml` contributing
//!    commands, launch profiles, themes and snippets — no code required.
//! 3. **Hook processes**: a manifest may name a program that receives
//!    lifecycle events as JSON lines and answers with actions, so plugins
//!    can be written in any language.

pub mod api;
pub mod host;
pub mod manifest;

pub use api::{Contributions, Plugin, PluginAction, PluginContext, PluginInfo, Snippet};
pub use host::PluginHost;
pub use manifest::{Manifest, ManifestPlugin};

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::time::Duration;

    use super::*;

    #[test]
    fn manifest_plugin_contributes_and_runs() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("hello");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(
            p.join("plugin.toml"),
            r#"
id = "hello"
name = "Hello"
[[commands]]
id = "greet"
title = "Greet"
send_text = "echo hi\n"
notify = "sent"
[[profiles]]
id = "top"
name = "top"
command = "top"
[[snippets]]
name = "ll"
text = "ls -la"
[[themes]]
file = "t.css"
"#,
        )
        .unwrap();
        std::fs::write(p.join("t.css"), ":root{--background:#fff;--foreground:#000}").unwrap();

        let mut host = PluginHost::new(vec![]);
        host.load_dir(dir.path());
        assert!(host.errors().is_empty(), "{:?}", host.errors());
        let c = host.contributions();
        assert_eq!(c.commands[0].id, "hello.greet");
        assert_eq!(c.profiles[0].id, "plugin:hello:top");
        assert_eq!(c.snippets[0].text, "ls -la");
        assert_eq!(c.themes[0].id, "t");

        assert!(host.run_command("hello.greet"));
        let actions = host.drain_actions();
        assert_eq!(actions.len(), 2);
        assert!(matches!(&actions[0].1, PluginAction::SendText { text } if text == "echo hi\n"));
        assert!(!host.run_command("nope.cmd"));
    }

    #[cfg(unix)]
    #[test]
    fn hook_process_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("echoer");
        std::fs::create_dir_all(&p).unwrap();
        // For every input line, answer with a notify action.
        std::fs::write(
            p.join("plugin.toml"),
            "id = \"echoer\"\n[hook]\ncommand = \"sh\"\nargs = [\"-c\", \"while read l; do echo '{\\\"action\\\":\\\"notify\\\",\\\"text\\\":\\\"got\\\"}'; done\"]\n",
        )
        .unwrap();
        let mut host = PluginHost::new(vec![]);
        host.load_dir(dir.path());
        assert!(host.errors().is_empty(), "{:?}", host.errors());
        host.emit(&redshell_core::AppEvent::Started { version: "t".into() });
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let actions = host.drain_actions();
            if let Some((id, PluginAction::Notify { text })) = actions.into_iter().next() {
                assert_eq!((id.as_str(), text.as_str()), ("echoer", "got"));
                break;
            }
            assert!(std::time::Instant::now() < deadline, "hook never answered");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn failed_activation_leaves_no_contributions() {
        struct Broken;
        impl Plugin for Broken {
            fn info(&self) -> PluginInfo {
                PluginInfo { id: "broken".into(), ..Default::default() }
            }
            fn activate(&mut self, ctx: &mut PluginContext<'_>) -> anyhow::Result<()> {
                ctx.command("half", "Half registered");
                anyhow::bail!("missing dependency")
            }
        }
        let mut host = PluginHost::new(vec![]);
        host.register(Box::new(Broken));
        assert!(host.contributions().commands.is_empty());
        assert_eq!(host.errors().len(), 1);
        assert_eq!(host.plugins().count(), 0);
    }

    #[test]
    fn dotted_plugin_ids_route_commands() {
        struct P(&'static str, std::sync::Arc<parking_lot::Mutex<Vec<String>>>);
        impl Plugin for P {
            fn info(&self) -> PluginInfo {
                PluginInfo { id: self.0.into(), ..Default::default() }
            }
            fn activate(&mut self, ctx: &mut PluginContext<'_>) -> anyhow::Result<()> {
                ctx.command("run", "Run");
                Ok(())
            }
            fn run_command(&mut self, command: &str) -> anyhow::Result<Vec<PluginAction>> {
                self.1.lock().push(format!("{}:{command}", self.0));
                Ok(Vec::new())
            }
        }
        let log = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
        let mut host = PluginHost::new(vec![]);
        host.register(Box::new(P("com", log.clone())));
        host.register(Box::new(P("com.example.git", log.clone())));
        assert_eq!(host.contributions().commands[1].id, "com.example.git.run");
        assert!(host.run_command("com.example.git.run"));
        assert!(host.run_command("com.run"));
        assert!(!host.run_command("com."));
        assert!(!host.run_command("other.run"));
        assert_eq!(*log.lock(), ["com.example.git:run", "com:run"]);
    }

    #[cfg(unix)]
    #[test]
    fn hook_that_never_reads_does_not_block_events() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("deaf");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("plugin.toml"), "id = \"deaf\"\n[hook]\ncommand = \"sleep\"\nargs = [\"30\"]\n").unwrap();
        let mut host = PluginHost::new(vec![]);
        host.load_dir(dir.path());
        assert!(host.errors().is_empty(), "{:?}", host.errors());
        let (done_tx, done_rx) = crossbeam_channel::bounded(1);
        std::thread::spawn(move || {
            // Far more than a pipe buffer holds.
            let event = redshell_core::AppEvent::ThemeChanged { theme: "x".repeat(1000) };
            for _ in 0..5_000 {
                host.emit(&event);
            }
            drop(host);
            let _ = done_tx.send(());
        });
        assert!(done_rx.recv_timeout(Duration::from_secs(10)).is_ok(), "emit blocked on a hook that does not read");
    }

    #[test]
    fn disabled_plugins_are_skipped() {
        struct P;
        impl Plugin for P {
            fn info(&self) -> PluginInfo {
                PluginInfo { id: "p".into(), ..Default::default() }
            }
            fn activate(&mut self, ctx: &mut PluginContext<'_>) -> anyhow::Result<()> {
                ctx.command("x", "X");
                Ok(())
            }
        }
        let mut host = PluginHost::new(vec!["p".into()]);
        host.register(Box::new(P));
        assert!(host.contributions().commands.is_empty());
    }
}
