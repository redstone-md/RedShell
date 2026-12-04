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
use parking_lot::{Mutex, RwLock};
use redshell_core::Settings;
use redshell_core::settings::SettingsFile;

const CONFIG_FILE: &str = "config.toml";

/// Written when the config directory has no `config.toml` yet.
const TEMPLATE: &str = r#"# redshell-server configuration: the desktop's config.toml format.
# [ssh], [agents] and [terminal] mean what they mean on the desktop.
# Reference: docs/REMOTE.md and docs/CONFIG.md

[server]
listen = "127.0.0.1:4747"            # anything but loopback needs tls_cert and tls_key
# public_url = "https://box.example.ts.net"
# tls_cert = "/etc/redshell-server/cert.pem"
# tls_key = "/etc/redshell-server/key.pem"
# trusted_proxies = ["127.0.0.1", "::1"]  # the proxy; loopback by default with an https public_url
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
    /// `trusted_proxies` was empty, and loopback is trusted instead: see
    /// [`Self::from_settings`].
    pub assumed_local_proxy: bool,
    pub approval_timeout: Duration,
    /// Connection limits of the public listener (not in `config.toml`).
    pub limits: crate::connections::Limits,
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
        let path = dir.join(CONFIG_FILE);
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
    ///
    /// A server on loopback, without TLS of its own but with an https
    /// `public_url`, is behind a TLS proxy on the same machine (Tailscale
    /// Serve, cloudflared), so every client arrives from loopback. Without
    /// `trusted_proxies`, loopback is trusted: otherwise the sign-in backoff
    /// would count all clients as one.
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
        let mut trusted_proxies: Vec<IpAddr> = s
            .trusted_proxies
            .iter()
            .map(|p| p.parse().with_context(|| format!("server.trusted_proxies: {p:?} is not an IP address")))
            .collect::<anyhow::Result<_>>()?;
        let proxied = public_origin.as_deref().is_some_and(|o| o.starts_with("https://"));
        let assumed_local_proxy = proxied && tls.is_none() && listen.ip().is_loopback() && trusted_proxies.is_empty();
        if assumed_local_proxy {
            trusted_proxies = vec![IpAddr::from([127, 0, 0, 1]), IpAddr::from(std::net::Ipv6Addr::LOCALHOST)];
        }
        Ok(Self {
            dir: dir.to_owned(),
            listen,
            public_origin,
            tls,
            trusted_proxies,
            assumed_local_proxy,
            approval_timeout: Duration::from_secs(s.approval_timeout_secs.max(1)),
            limits: Default::default(),
            settings,
        })
    }

    pub fn file(&self) -> PathBuf {
        self.dir.join(CONFIG_FILE)
    }

    pub fn database(&self) -> PathBuf {
        self.dir.join("server.sqlite3")
    }

    /// Per-session files (hook settings), private to the server's user.
    pub fn runtime_dir(&self) -> PathBuf {
        self.dir.join("run")
    }

    /// Whether clients reach the server over https: built-in TLS, or an
    /// https `public_url` in front of it.
    pub fn https(&self) -> bool {
        self.tls.is_some() || self.public_origin.as_deref().is_some_and(|o| o.starts_with("https://"))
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

/// `config.toml` while the server runs: the settings new sessions start
/// with, and changes written back into the file in place, its comments and
/// layout kept (`redshell-core`'s settings edit path).
pub struct LiveSettings {
    path: PathBuf,
    current: RwLock<Settings>,
    /// One edit at a time, from reading the file to writing it.
    editing: Mutex<()>,
}

/// Why a settings change did not happen.
#[derive(Debug, thiserror::Error)]
pub enum EditError<E> {
    /// The change itself was refused.
    #[error(transparent)]
    Refused(E),
    /// The file could not be read or written.
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

impl LiveSettings {
    pub fn new(path: PathBuf, settings: Settings) -> Self {
        Self { path, current: RwLock::new(settings), editing: Mutex::new(()) }
    }

    pub fn get(&self) -> Settings {
        self.current.read().clone()
    }

    /// Applies `change` to the file as it is on disk now, writes the
    /// difference back and makes the result current, so the server also
    /// takes up other changes made to the file since it started. A file
    /// that does not load is left alone.
    pub fn edit<R, E>(&self, change: impl FnOnce(&mut Settings) -> Result<R, E>) -> Result<R, EditError<E>> {
        let _turn = self.editing.lock();
        if !self.path.exists() {
            return Err(anyhow::anyhow!("{} is gone", self.path.display()).into());
        }
        let (file, old) = SettingsFile::open(self.path.clone());
        if let Some(error) = file.error() {
            return Err(anyhow::anyhow!("{error}").into());
        }
        let mut new = old.clone();
        let result = change(&mut new).map_err(EditError::Refused)?;
        file.save_changes(&old, &new)?;
        *self.current.write() = new.sanitized();
        Ok(result)
    }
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
    fn edits_keep_the_file_and_apply_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        let mine = "# mine\n[ssh]\nimport_ssh_config = false # keep\n";
        std::fs::write(&path, mine).unwrap();
        let live = LiveSettings::new(path.clone(), Settings::default());
        let refused: Result<(), _> = live.edit(|_| Err("no"));
        assert!(matches!(refused, Err(EditError::Refused("no"))));
        let host =
            redshell_core::settings::SshHost { name: "box".into(), host: "box.lan".into(), ..Default::default() };
        live.edit(|s| {
            s.ssh.hosts.push(host);
            Ok::<_, ()>(())
        })
        .unwrap();
        assert_eq!(live.get().ssh.hosts[0].name, "box");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(mine), "{text}");
        assert!(text.contains("[[ssh.hosts]]") && text.contains("name = \"box\""), "{text}");
        std::fs::write(&path, "[ssh\n").unwrap();
        assert!(matches!(live.edit(|_| Ok::<_, ()>(())), Err(EditError::Failed(_))), "a broken file is left alone");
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

    #[test]
    fn a_local_tls_proxy_is_trusted_when_none_is_named() {
        let proxied = config("[server]\npublic_url = \"https://box.ts.net\"\n").unwrap();
        assert!(proxied.assumed_local_proxy);
        assert_eq!(proxied.trusted_proxies, ["127.0.0.1".parse::<IpAddr>().unwrap(), "::1".parse().unwrap()]);
        let named = config("[server]\npublic_url = \"https://box.ts.net\"\ntrusted_proxies = [\"10.0.0.2\"]\n");
        assert_eq!(named.unwrap().trusted_proxies, ["10.0.0.2".parse::<IpAddr>().unwrap()]);
        for direct in ["", "[server]\npublic_url = \"http://localhost:4747\"\n"] {
            let direct = config(direct).unwrap();
            assert!(!direct.assumed_local_proxy && direct.trusted_proxies.is_empty());
        }
    }
}
