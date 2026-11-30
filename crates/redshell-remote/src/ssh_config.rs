//! Minimal OpenSSH `config` reader: enough to list concrete hosts.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SshConfigHost {
    pub alias: String,
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
}

/// OpenSSH refuses deeper `Include` nesting too (and it stops include loops).
const MAX_INCLUDE_DEPTH: usize = 16;

/// Parses `text`, following `Include` directives. Relative include paths are
/// resolved against `base_dir` (`~/.ssh` for the user config), as OpenSSH does,
/// also inside included files.
pub fn parse(text: &str, base_dir: Option<&Path>) -> Vec<SshConfigHost> {
    let mut hosts = Vec::new();
    parse_into(text, base_dir, 0, &mut hosts);
    hosts
}

fn parse_into(text: &str, base_dir: Option<&Path>, depth: usize, hosts: &mut Vec<SshConfigHost>) {
    let mut current: Vec<usize> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = split_directive(line) else { continue };
        match key.as_str() {
            "host" => {
                current.clear();
                for alias in words(value) {
                    if alias.is_empty() || alias.contains(['*', '?', '!']) {
                        continue;
                    }
                    // A host may be configured over several blocks; the
                    // first value of each option wins, as in OpenSSH.
                    let idx = match hosts.iter().position(|h| h.alias == alias) {
                        Some(idx) => idx,
                        None => {
                            hosts.push(SshConfigHost { alias, ..Default::default() });
                            hosts.len() - 1
                        }
                    };
                    current.push(idx);
                }
            }
            "match" => current.clear(),
            "include" => {
                let Some(base) = base_dir else { continue };
                if depth >= MAX_INCLUDE_DEPTH {
                    log::warn!("ssh config: Include nested too deeply, ignoring {value}");
                    continue;
                }
                for pattern in words(value) {
                    for path in expand_glob(&expand(&pattern, base)) {
                        if let Ok(text) = std::fs::read_to_string(&path) {
                            parse_into(&text, Some(base), depth + 1, hosts);
                        }
                    }
                }
            }
            "hostname" => set_first(hosts, &current, value, |h| &mut h.hostname),
            "user" => set_first(hosts, &current, value, |h| &mut h.user),
            "port" => {
                for &i in &current {
                    if hosts[i].port.is_none() {
                        hosts[i].port = unquote(value).parse().ok();
                    }
                }
            }
            _ => {}
        }
    }
}

/// `Key value`, `Key=value` or `Key = value`; keys are case-insensitive.
fn split_directive(line: &str) -> Option<(String, &str)> {
    let end = line.find(|c: char| c.is_whitespace() || c == '=')?;
    let (key, rest) = line.split_at(end);
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest).trim();
    Some((key.to_ascii_lowercase(), rest))
}

fn set_first(
    hosts: &mut [SshConfigHost],
    current: &[usize],
    value: &str,
    field: impl Fn(&mut SshConfigHost) -> &mut Option<String>,
) {
    for &i in current {
        let slot = field(&mut hosts[i]);
        if slot.is_none() {
            *slot = Some(unquote(value).to_owned());
        }
    }
}

fn unquote(value: &str) -> &str {
    value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value)
}

/// Splits arguments on whitespace, honouring double quotes (`Host "a b" c`).
fn words(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut in_word = false;
    for c in value.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                in_word = true;
            }
            c if c.is_whitespace() && !quoted => {
                if in_word {
                    out.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            c => {
                word.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        out.push(word);
    }
    out
}

fn expand(pattern: &str, base: &Path) -> PathBuf {
    if let Some(rest) = pattern.strip_prefix("~/").or_else(|| pattern.strip_prefix("~\\")) {
        return dirs::home_dir().unwrap_or_default().join(rest);
    }
    let p = Path::new(pattern);
    if p.is_absolute() { p.to_owned() } else { base.join(p) }
}

/// Expands `*` and `?` in any path component (`config.d/*`, `*/config`), in
/// sorted order like glob(3). Paths without wildcards are returned as is.
fn expand_glob(path: &Path) -> Vec<PathBuf> {
    let mut candidates = vec![PathBuf::new()];
    for component in path.components() {
        let part = component.as_os_str().to_string_lossy();
        if !part.contains(['*', '?']) {
            candidates.iter_mut().for_each(|c| c.push(component));
            continue;
        }
        let mut next = Vec::new();
        for dir in &candidates {
            let Ok(entries) = std::fs::read_dir(if dir.as_os_str().is_empty() { Path::new(".") } else { dir }) else {
                continue;
            };
            let mut matched: Vec<PathBuf> = entries
                .flatten()
                .filter(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    // Like the shell, wildcards don't match hidden files.
                    !name.starts_with('.') && wildcard_match(&part, &name)
                })
                .map(|e| dir.join(e.file_name()))
                .collect();
            matched.sort();
            next.extend(matched);
        }
        candidates = next;
    }
    candidates
}

/// `*` matches any run of characters, `?` exactly one.
fn wildcard_match(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pattern.chars().collect(), name.chars().collect());
    let (mut pi, mut ni) = (0, 0);
    let mut backtrack: Option<(usize, usize)> = None;
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            backtrack = Some((pi, ni));
            pi += 1;
        } else if let Some((bp, bn)) = backtrack {
            pi = bp + 1;
            ni = bn + 1;
            backtrack = Some((bp, bn + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// Reads `~/.ssh/config` (or `path`).
pub fn load(path: Option<&Path>) -> Vec<SshConfigHost> {
    let default = dirs::home_dir().map(|h| h.join(".ssh").join("config"));
    let Some(path) = path.map(Path::to_owned).or(default) else { return Vec::new() };
    std::fs::read_to_string(&path).map(|t| parse(&t, path.parent())).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn syntax_variants() {
        let hosts = parse(
            "HOST \"my box\" other\n\tHOSTNAME=box.lan\n  user = \"admin\"\n  PORT=22\n\
             Match host other exec \"true\"\n  User ignored\n\
             Host other\n  User second-block\n  HostName later-ignored\n\
             Host !neg real\n  Port nope\n",
            None,
        );
        let get = |a: &str| hosts.iter().find(|h| h.alias == a).unwrap_or_else(|| panic!("{a}: {hosts:?}"));
        assert_eq!(hosts.len(), 3, "{hosts:?}");
        assert_eq!(get("my box").hostname.as_deref(), Some("box.lan"));
        assert_eq!(get("my box").user.as_deref(), Some("admin"));
        assert_eq!(get("my box").port, Some(22));
        // Match blocks don't apply; a later block only fills missing values.
        assert_eq!(get("other").user.as_deref(), Some("admin"));
        assert_eq!(get("other").hostname.as_deref(), Some("box.lan"));
        assert_eq!(get("real").port, None);
    }

    #[test]
    fn include_globs_relative_to_ssh_dir() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = dir.path();
        std::fs::create_dir_all(ssh.join("config.d")).unwrap();
        std::fs::create_dir_all(ssh.join("teams/a")).unwrap();
        std::fs::write(ssh.join("config.d/10-work"), "Host work\n  HostName work.example\n").unwrap();
        std::fs::write(ssh.join("config.d/20-home.conf"), "Host home\n").unwrap();
        std::fs::write(ssh.join("config.d/.hidden"), "Host hidden\n").unwrap();
        // Relative includes inside included files are still relative to ~/.ssh.
        std::fs::write(ssh.join("teams/a/config"), "Include config.d/20-home.conf\nHost team-a\n").unwrap();
        // An include loop must terminate.
        std::fs::write(ssh.join("loop"), "Include loop\nHost looped\n").unwrap();
        let hosts = parse("Include config.d/*\nInclude teams/*/config \"loop\"\nHost main\n", Some(ssh));
        let aliases: Vec<_> = hosts.iter().map(|h| h.alias.as_str()).collect();
        assert_eq!(aliases, ["work", "home", "team-a", "looped", "main"]);
        assert_eq!(hosts[0].hostname.as_deref(), Some("work.example"));
    }

    #[test]
    fn wildcards() {
        assert!(wildcard_match("*", "anything"));
        assert!(wildcard_match("*.conf", "a.conf"));
        assert!(!wildcard_match("*.conf", "a.conf.bak"));
        assert!(wildcard_match("a?c*", "abcdef"));
        assert!(!wildcard_match("a?c", "ac"));
        assert!(wildcard_match("*a*b*", "xxaxxbxx"));
    }
}
