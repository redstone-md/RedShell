//! Codex: its `notify` program reports finished turns.
//!
//! Codex runs the `notify` command after each turn with one more argument,
//! a JSON object such as `{"type": "agent-turn-complete",
//! "last-assistant-message": "…", "cwd": "…", …}`. The command is
//! `redshell-server hook codex`, which posts that JSON to the URL in
//! [`URL_ENV`]. The URL (with its token) travels in the environment rather
//! than on the command line, which every user of the machine can read.
//!
//! `-c notify=…` replaces the `notify` the user set in Codex's own
//! `config.toml`, so the hook runs that program afterwards, as Codex would
//! have.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, ensure};
use axum::body::Bytes;
use http_body_util::Full;
use hyper::header::{CONTENT_TYPE, HOST};
use serde::Deserialize;

/// Environment variable with the session's hook URL.
pub const URL_ENV: &str = "REDSHELL_HOOK_URL";

/// The `-c` override: `notify=["<this binary>", "hook", "codex"]`. A JSON
/// array of strings is valid TOML, which is how Codex parses `-c` values.
pub fn notify_override(exe: &Path) -> String {
    let argv = [exe.display().to_string(), "hook".into(), "codex".into()];
    format!("notify={}", serde_json::to_string(&argv).unwrap_or_default())
}

/// The notify payload fields we use.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Notify {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "last-assistant-message")]
    pub last_assistant_message: Option<String>,
}

impl Notify {
    pub fn turn_complete(&self) -> bool {
        self.kind == "agent-turn-complete"
    }
}

/// `redshell-server hook codex <json>`: posts the payload to the hook
/// listener at `url` (from [`URL_ENV`]), then runs the user's own `notify`
/// program with it. A failed post is reported after that program ran.
pub async fn hook(url: Option<String>, payload: String) -> anyhow::Result<()> {
    let posted = match url {
        Some(url) => post_notify(&url, payload.clone()).await,
        None => Err(anyhow::anyhow!("{URL_ENV} is not set: run by Codex inside a server session")),
    };
    let home = std::env::var_os("CODEX_HOME").map(PathBuf::from);
    if let Some(argv) = user_notify(home, dirs::home_dir()) {
        let (program, args) = argv.split_first().context("empty notify")?;
        let status = std::process::Command::new(program).args(args).arg(&payload).env_remove(URL_ENV).status();
        match status {
            Ok(status) if !status.success() => log::warn!("your Codex notify program ({program}) exited with {status}"),
            Ok(_) => {}
            Err(err) => log::warn!("running your Codex notify program ({program}): {err}"),
        }
    }
    posted
}

/// The `notify` program set in Codex's `config.toml` (in `codex_home`,
/// else `~/.codex`), unless it is this hook itself.
pub fn user_notify(codex_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<Vec<String>> {
    let dir = codex_home.or_else(|| home.map(|h| h.join(".codex")))?;
    let text = std::fs::read_to_string(dir.join("config.toml")).ok()?;
    let config: toml::Table = toml::from_str(&text).ok()?;
    let argv: Vec<String> =
        config.get("notify")?.as_array()?.iter().map(|v| v.as_str().map(str::to_owned)).collect::<Option<_>>()?;
    let ours = argv.get(1..).is_some_and(|rest| rest == ["hook", "codex"]);
    (!argv.is_empty() && !ours).then_some(argv)
}

/// Posts a notify payload to the hook listener at `url`.
pub async fn post_notify(url: &str, payload: String) -> anyhow::Result<()> {
    let uri: hyper::Uri = url.parse().with_context(|| format!("{URL_ENV} is not a URL"))?;
    let authority = uri.authority().context("the hook URL has no host")?.as_str().to_owned();
    let stream = tokio::net::TcpStream::connect(&authority).await.context("connecting to redshell-server")?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(stream)).await?;
    tokio::spawn(connection);
    let request = hyper::Request::post(uri.path())
        .header(HOST, authority)
        .header(CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(payload)))?;
    let response = sender.send_request(request).await?;
    ensure!(response.status().is_success(), "redshell-server answered {}", response.status());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_is_a_toml_array() {
        let value = notify_override(Path::new("/opt/redshell server/bin"));
        let parsed: toml::Table = toml::from_str(&value).unwrap();
        assert_eq!(parsed["notify"].as_array().unwrap()[0].as_str(), Some("/opt/redshell server/bin"));
        let notify: Notify =
            serde_json::from_str(r#"{"type":"agent-turn-complete","last-assistant-message":"Done","thread-id":"t"}"#)
                .unwrap();
        assert!(notify.turn_complete());
        assert_eq!(notify.last_assistant_message.as_deref(), Some("Done"));
    }

    #[test]
    fn the_users_notify_is_found_where_codex_looks() {
        let dir = tempfile::tempdir().unwrap();
        let (codex_home, home) = (dir.path().join("codex"), dir.path().join("home"));
        for folder in [&codex_home, &home.join(".codex")] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(home.join(".codex/config.toml"), "notify = [\"notify-send\", \"Codex\"]\n").unwrap();
        assert_eq!(user_notify(None, Some(home.clone())), Some(vec!["notify-send".into(), "Codex".into()]));
        assert_eq!(user_notify(Some(codex_home.clone()), Some(home.clone())), None, "CODEX_HOME wins");
        std::fs::write(codex_home.join("config.toml"), "notify = [\"/opt/redshell-server\", \"hook\", \"codex\"]\n")
            .unwrap();
        assert_eq!(user_notify(Some(codex_home.clone()), None), None, "never itself");
        std::fs::write(codex_home.join("config.toml"), "model = \"o3\"\n").unwrap();
        assert_eq!(user_notify(Some(codex_home), None), None);
    }
}
