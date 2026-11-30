//! Minimal OpenSSH `config` reader: enough to list concrete hosts.

use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SshConfigHost {
    pub alias: String,
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
}

/// Parses `text`, following `Include` directives relative to `base_dir`.
pub fn parse(text: &str, base_dir: Option<&Path>) -> Vec<SshConfigHost> {
    let mut hosts: Vec<SshConfigHost> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = match line.split_once(|c: char| c.is_whitespace() || c == '=') {
            Some((k, v)) => {
                (k.to_ascii_lowercase(), v.trim().trim_start_matches('=').trim().trim_matches('"').to_owned())
            }
            None => continue,
        };
        match key.as_str() {
            "host" => {
                current.clear();
                for alias in value.split_whitespace() {
                    if alias.contains(['*', '?', '!']) {
                        continue;
                    }
                    current.push(hosts.len());
                    hosts.push(SshConfigHost { alias: alias.to_owned(), ..Default::default() });
                }
            }
            "match" => current.clear(),
            "include" => {
                if let Some(base) = base_dir {
                    for pattern in value.split_whitespace() {
                        let path = expand(pattern, base);
                        if let Ok(text) = std::fs::read_to_string(&path) {
                            hosts.extend(parse(&text, path.parent()));
                        }
                    }
                }
            }
            "hostname" => current.iter().for_each(|&i| hosts[i].hostname = Some(value.clone())),
            "user" => current.iter().for_each(|&i| hosts[i].user = Some(value.clone())),
            "port" => current.iter().for_each(|&i| hosts[i].port = value.parse().ok()),
            _ => {}
        }
    }
    hosts
}

fn expand(pattern: &str, base: &Path) -> std::path::PathBuf {
    if let Some(rest) = pattern.strip_prefix("~/") {
        return dirs::home_dir().unwrap_or_default().join(rest);
    }
    let p = Path::new(pattern);
    if p.is_absolute() { p.to_owned() } else { base.join(p) }
}

/// Reads `~/.ssh/config` (or `path`).
pub fn load(path: Option<&Path>) -> Vec<SshConfigHost> {
    let default = dirs::home_dir().map(|h| h.join(".ssh").join("config"));
    let Some(path) = path.map(Path::to_owned).or(default) else { return Vec::new() };
    std::fs::read_to_string(&path).map(|t| parse(&t, path.parent())).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_hosts() {
        let hosts = super::parse(
            "Host *\n  ServerAliveInterval 30\nHost prod web\n  HostName 10.0.0.1\n  User deploy\n  Port 2222\nHost=dev\n",
            None,
        );
        assert_eq!(hosts.len(), 3);
        assert_eq!(hosts[0].alias, "prod");
        assert_eq!(hosts[1].hostname.as_deref(), Some("10.0.0.1"));
        assert_eq!(hosts[1].port, Some(2222));
        assert_eq!(hosts[2].alias, "dev");
    }
}
