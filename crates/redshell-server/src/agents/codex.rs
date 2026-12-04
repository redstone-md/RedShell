//! Codex: its `notify` program reports finished turns.
//!
//! Codex runs the `notify` command after each turn with one more argument,
//! a JSON object such as `{"type": "agent-turn-complete",
//! "last-assistant-message": "…", "cwd": "…", …}`. The command is
//! `redshell-server hook codex`, which posts that JSON to the URL in
//! [`URL_ENV`]. The URL (with its token) travels in the environment rather
//! than on the command line, which every user of the machine can read.

use std::path::Path;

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
/// listener of the session it runs in.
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
}
