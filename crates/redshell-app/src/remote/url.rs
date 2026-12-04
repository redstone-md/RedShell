//! A server's address as the desktop keeps it.

use std::fmt;
use std::net::IpAddr;

use reqwest::Url;

/// Why an address can't be a server's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UrlError {
    Invalid,
    /// Not `https` (or `http`).
    Scheme,
    /// `http` to a machine other than this one: a bearer token would
    /// cross the network in clear.
    Insecure,
    /// A user name, password, query or fragment, which a server address
    /// never has.
    Extra,
}

impl fmt::Display for UrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Invalid => "Enter the server's address, like https://box.tailnet.ts.net.",
            Self::Scheme => "The address starts with https://.",
            Self::Insecure => "Use https://. Plain http:// is only for a server on this computer.",
            Self::Extra => "Enter only the server's address, without a name, password, ? or #.",
        })
    }
}

impl std::error::Error for UrlError {}

/// The address of a RedShell server: `https://…`, or `http://` to this
/// computer only (`localhost`, `127.0.0.1`, `::1`), with no trailing
/// slash. It names the server in `config.toml`, in the keychain and in
/// restored tabs, so equal servers have equal addresses.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ServerUrl {
    url: Url,
    text: String,
}

impl ServerUrl {
    /// Reads an address as typed; one without a scheme is `https`.
    pub fn parse(text: &str) -> Result<Self, UrlError> {
        let text = text.trim();
        let with_scheme = if text.contains("://") { text.to_owned() } else { format!("https://{text}") };
        let url = Url::parse(&with_scheme).map_err(|_| UrlError::Invalid)?;
        let host = url.host_str().filter(|h| !h.is_empty()).ok_or(UrlError::Invalid)?;
        if !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
            return Err(UrlError::Extra);
        }
        match url.scheme() {
            "https" => {}
            "http" if is_loopback(host) => {}
            "http" => return Err(UrlError::Insecure),
            _ => return Err(UrlError::Scheme),
        }
        let text = url.as_str().trim_end_matches('/').to_owned();
        Ok(Self { url, text })
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The host (and port) for showing: `box.tailnet.ts.net`.
    pub fn host(&self) -> String {
        match self.url.port() {
            Some(port) => format!("{}:{port}", self.url.host_str().unwrap_or_default()),
            None => self.url.host_str().unwrap_or_default().to_owned(),
        }
    }

    /// The URL of `/api/<segments…>`, each segment escaped.
    pub fn api(&self, segments: &[&str]) -> Url {
        self.join(std::iter::once("api").chain(segments.iter().copied()))
    }

    /// The WebSocket address, `wss://…/api/ws` (`ws://` over `http`).
    pub fn websocket(&self) -> Url {
        let mut url = self.api(&["ws"]);
        let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
        // Switching between these schemes always succeeds.
        let _ = url.set_scheme(scheme);
        url
    }

    /// The page where a signed-in browser approves a pairing request.
    pub fn pair_page(&self) -> Url {
        self.join(["pair"])
    }

    fn join<'a>(&self, segments: impl IntoIterator<Item = &'a str>) -> Url {
        let mut url = self.url.clone();
        if let Ok(mut path) = url.path_segments_mut() {
            path.pop_if_empty().extend(segments);
        }
        url
    }
}

impl fmt::Display for ServerUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// Whether `host` (as a URL writes it) is this computer.
fn is_loopback(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost") || bare.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_normalised() {
        let url = ServerUrl::parse("  Box.Tailnet.ts.net/ ").unwrap();
        assert_eq!(url.as_str(), "https://box.tailnet.ts.net");
        assert_eq!(ServerUrl::parse("https://box.tailnet.ts.net").unwrap(), url);
        let proxied = ServerUrl::parse("https://example.com:8443/redshell/").unwrap();
        assert_eq!(proxied.as_str(), "https://example.com:8443/redshell");
        assert_eq!(proxied.host(), "example.com:8443");
        assert_eq!(proxied.api(&["hosts", "my box"]).as_str(), "https://example.com:8443/redshell/api/hosts/my%20box");
        assert_eq!(proxied.websocket().as_str(), "wss://example.com:8443/redshell/api/ws");
        assert_eq!(proxied.pair_page().as_str(), "https://example.com:8443/redshell/pair");
    }

    #[test]
    fn plain_http_only_reaches_this_computer() {
        for ok in ["http://127.0.0.1:4747", "http://localhost:4747", "http://[::1]:4747", "http://127.1.2.3"] {
            assert!(ServerUrl::parse(ok).is_ok(), "{ok}");
        }
        assert_eq!(
            ServerUrl::parse("http://127.0.0.1:4747").unwrap().websocket().as_str(),
            "ws://127.0.0.1:4747/api/ws"
        );
        for (bad, error) in [
            ("http://box.lan:4747", UrlError::Insecure),
            ("http://192.168.1.2", UrlError::Insecure),
            ("http://localhost.evil.com", UrlError::Insecure),
            ("ftp://box", UrlError::Scheme),
            ("https://me:pw@box", UrlError::Extra),
            ("https://box/?code=KX7", UrlError::Extra),
            ("https://", UrlError::Invalid),
            ("", UrlError::Invalid),
        ] {
            assert_eq!(ServerUrl::parse(bad), Err(error), "{bad}");
        }
    }
}
