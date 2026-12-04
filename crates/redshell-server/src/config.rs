//! Where the server keeps its files and what `config.toml` tells it.
//!
//! The config directory holds `config.toml` (the desktop's format plus a
//! `[server]` section), the SQLite database, shell integration scripts and
//! `run/`, a private folder for per-session files that live only while the
//! server runs (agent hook settings).

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, bail};
use redshell_core::Settings;
use redshell_core::settings::SettingsFile;

/// Written when the config directory has no `config.toml` yet.
const TEMPLATE: &str = r#"# redshell-server configuration: the desktop's config.toml format.
# [ssh], [agents] and [terminal] mean what they mean on the desktop.
# Reference: docs/REMOTE.md and docs/CONFIG.md

[server]
listen = "127.0.0.1:4747"            # anything but loopback needs tls_cert and tls_key
# public_url = "https://box.example.ts.net"
# tls_cert = "/etc/redshell-server/cert.pem"
# tls_key = "/etc/redshell-server/key.pem"
# trusted_proxies = ["127.0.0.1", "::1"]  # behind Tailscale Serve or cloudflared
approval_timeout_secs = 600

[ssh]
import_ssh_config = true
"#;

/// PEM files for built-in TLS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsFiles {
    pub cert: PathBuf,
    pub key: PathBuf,
}

/// The server's configuration, checked.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub dir: PathBuf,
    pub settings: Settings,
    pub listen: SocketAddr,
    /// Origin (`https://host[:port]`) of `public_url`.
    pub public_origin: Option<String>,
    pub tls: Option<TlsFiles>,
    pub trusted_proxies: Vec<IpAddr>,
    pub approval_timeout: Duration,
}

impl ServerConfig {
    /// `~/.config/redshell-server` (or the platform's equivalent).
    pub fn default_dir() -> PathBuf {
        dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("redshell-server")
    }

    /// Reads `<dir>/config.toml`, writing a commented template first when it
    /// is missing. Unlike the desktop, a broken file stops the server: it
    /// would otherwise start with settings nobody chose.
    pub fn load(dir: &Path) -> anyhow::Result<Self> {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        restrict_dir(dir)?;
        let path = dir.join("config.toml");
        if !path.exists() {
            std::fs::write(&path, TEMPLATE).with_context(|| format!("writing {}", path.display()))?;
        }
        let (file, settings) = SettingsFile::open(path);
        if let Some(error) = file.error() {
            bail!("{error}");
        }
        Self::from_settings(dir, settings.sanitized())
    }

    /// Checks the `[server]` section of `settings`.
    pub fn from_settings(dir: &Path, settings: Settings) -> anyhow::Result<Self> {
        let s = &settings.server;
        let listen: SocketAddr =
            s.listen.parse().with_context(|| format!("server.listen = {:?} is not an address:port", s.listen))?;
        let tls = match (&s.tls_cert, &s.tls_key) {
            (Some(cert), Some(key)) => Some(TlsFiles { cert: cert.clone(), key: key.clone() }),
            (None, None) => None,
            _ => bail!("server.tls_cert and server.tls_key go together"),
        };
        if tls.is_none() && !listen.ip().is_loopback() {
            bail!(
                "server.listen = {listen} is reachable from the network, but there is no TLS: set server.tls_cert and \
                 server.tls_key, or listen on 127.0.0.1 behind a TLS proxy (Tailscale Serve, cloudflared)"
            );
        }
        let public_origin = s.public_url.as_deref().map(origin_of).transpose()?;
        let trusted_proxies = s
            .trusted_proxies
            .iter()
            .map(|p| p.parse().with_context(|| format!("server.trusted_proxies: {p:?} is not an IP address")))
            .collect::<anyhow::Result<_>>()?;
        Ok(Self {
            dir: dir.to_owned(),
            listen,
            public_origin,
            tls,
            trusted_proxies,
            approval_timeout: Duration::from_secs(s.approval_timeout_secs.max(1)),
            settings,
        })
    }

    pub fn database(&self) -> PathBuf {
        self.dir.join("server.sqlite3")
    }

    /// Per-session files (hook settings), private to the server's user.
    pub fn runtime_dir(&self) -> PathBuf {
        self.dir.join("run")
    }

    /// Where clients reach the server: `public_url`, else the address the
    /// listener is `bound` to.
    pub fn base_url(&self, bound: SocketAddr) -> String {
        self.public_origin.clone().unwrap_or_else(|| {
            let scheme = if self.tls.is_some() { "https" } else { "http" };
            format!("{scheme}://{bound}")
        })
    }
}

/// `https://Host:443/path` → `https://host`: scheme, host and a port that is
/// not the scheme's default, as browsers send it in `Origin`.
pub fn origin_of(url: &str) -> anyhow::Result<String> {
    let (scheme, rest) = url.split_once("://").with_context(|| format!("{url:?} is not a URL"))?;
    let scheme = scheme.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "https" => ":443",
        "http" => ":80",
        _ => bail!("{url:?} is not an http(s) URL"),
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    if authority.is_empty() || authority.contains('@') {
        bail!("{url:?} has no host");
    }
    let authority = authority.strip_suffix(default_port).unwrap_or(&authority);
    Ok(format!("{scheme}://{authority}"))
}

/// Makes `dir` private to the server's user (0700).
pub(crate) fn restrict_dir(dir: &Path) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("making {} private", dir.display()))?;
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(toml: &str) -> anyhow::Result<ServerConfig> {
        ServerConfig::from_settings(Path::new("/x"), Settings::from_toml(toml).unwrap())
    }

    #[test]
    fn plain_http_only_on_loopback() {
        assert!(config("").is_ok());
        assert!(config("[server]\nlisten = \"[::1]:4747\"\n").is_ok());
        let err = config("[server]\nlisten = \"0.0.0.0:4747\"\n").unwrap_err().to_string();
        assert!(err.contains("no TLS"), "{err}");
        let tls = "[server]\nlisten = \"0.0.0.0:443\"\ntls_cert = \"c.pem\"\ntls_key = \"k.pem\"\n";
        assert!(config(tls).unwrap().tls.is_some());
        assert!(config("[server]\ntls_cert = \"c.pem\"\n").is_err());
        assert!(config("[server]\nlisten = \"localhost\"\n").is_err());
    }

    #[test]
    fn origins_drop_paths_and_default_ports() {
        assert_eq!(origin_of("https://Box.ts.net/").unwrap(), "https://box.ts.net");
        assert_eq!(origin_of("https://box:443/app?x").unwrap(), "https://box");
        assert_eq!(origin_of("http://127.0.0.1:4747").unwrap(), "http://127.0.0.1:4747");
        assert!(origin_of("ftp://x").is_err());
        assert!(origin_of("https://").is_err());
        let c = config("[server]\npublic_url = \"https://box.ts.net\"\ntrusted_proxies = [\"127.0.0.1\"]\n").unwrap();
        assert_eq!(c.base_url(c.listen), "https://box.ts.net");
        assert!(config("[server]\ntrusted_proxies = [\"proxy\"]\n").is_err());
    }
}
