//! Where push requests may go. A push endpoint comes from a browser, so it
//! is input: the server only posts to `https` on the default port, to a
//! host name (never an IP literal) that resolves to public addresses only;
//! IPv6 ranges that reach IPv4 addresses (6to4, Teredo, NAT64) count as
//! not public, as the address inside may be private.
//! Name resolution goes through [`PublicResolver`], so a name that
//! resolves to a private address at sending time is refused too.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use reqwest::Url;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};

/// Longest endpoint accepted.
const MAX_ENDPOINT: usize = 2048;

/// The endpoint as a URL, if the server may post to it.
pub fn check_endpoint(endpoint: &str) -> Result<Url, String> {
    let refuse = |why: &str| Err(format!("this push endpoint is not accepted: {why}"));
    if endpoint.len() > MAX_ENDPOINT {
        return refuse("it is too long");
    }
    let Ok(url) = Url::parse(endpoint) else { return refuse("it is not a URL") };
    if url.scheme() != "https" {
        return refuse("it is not https");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return refuse("it carries credentials");
    }
    if url.port().is_some_and(|p| p != 443) {
        return refuse("it is not on port 443");
    }
    match url.host() {
        Some(url::Host::Domain(name)) if name.contains('.') && !name.ends_with(".localhost") => Ok(url),
        Some(url::Host::Domain(_)) => refuse("its host is not a public name"),
        Some(url::Host::Ipv4(_) | url::Host::Ipv6(_)) => refuse("its host is an IP address"),
        None => refuse("it has no host"),
    }
}

/// Whether `ip` is reachable on the public internet: not loopback,
/// private, shared (CGNAT and tailnets), link-local, multicast,
/// documentation or reserved, also when wrapped in an IPv6 address.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_v4(v4);
            }
            let s = v6.segments();
            // NAT64 (64:ff9b::/96) embeds an IPv4 address in the last 32 bits.
            if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                return is_public_v4(Ipv4Addr::from(((s[6] as u32) << 16) | s[7] as u32));
            }
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00 // unique local
                || (s[0] & 0xffc0) == 0xfe80 // link-local
                || (s[0] & 0xffc0) == 0xfec0 // site-local
                || (s[0] == 0x2001 && s[1] == 0x0db8) // documentation
                || (s[0] == 0x2001 && s[1] == 0) // Teredo, which tunnels to an IPv4 address
                || s[0] == 0x2002 // 6to4, which embeds an IPv4 address
                || s[..3] == [0x64, 0xff9b, 1] // local-use NAT64
                || s[..5] == [0, 0, 0, 0, 0]) // IPv4-compatible and other reserved
        }
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || a == 0
        || (a == 100 && (64..128).contains(&b)) // shared: CGNAT, Tailscale
        || (a == 192 && b == 0 && c == 0) // IETF protocol assignments
        || (a == 198 && (18..20).contains(&b)) // benchmarking
        || a >= 240) // reserved
}

/// Resolves names like the system does, keeping public addresses only.
#[derive(Debug, Clone, Copy, Default)]
pub struct PublicResolver;

impl Resolve for PublicResolver {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let host = name.as_str().to_owned();
            let found: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            let public: Vec<SocketAddr> = found.into_iter().filter(|a| is_public(a.ip())).collect();
            if public.is_empty() {
                return Err(format!("{host} has no public address").into());
            }
            Ok(Box::new(public.into_iter()) as Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_names_on_the_default_port() {
        assert!(check_endpoint("https://fcm.googleapis.com/fcm/send/abc").is_ok());
        assert!(check_endpoint("https://web.push.apple.com:443/QG").is_ok());
        for refused in [
            "http://fcm.googleapis.com/x",
            "https://fcm.googleapis.com:8443/x",
            "https://127.0.0.1/x",
            "https://[::1]/x",
            "https://10.0.0.1/x",
            "https://localhost/x",
            "https://box.localhost/x",
            "https://user:pw@push.example/x",
            "file:///etc/passwd",
            "not a url",
        ] {
            assert!(check_endpoint(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn private_and_special_addresses_are_not_public() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.100.100.100",
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "198.18.0.1",
            "::1",
            "::",
            "fd7a:115c:a1e0::1",
            "fe80::1",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
            "64:ff9b:1::8.8.8.8",
            "2002:a00:1::1",
            "2002:808:808::1",
            "2001:0:4136:e378::1",
            "2001:db8::1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["142.250.74.10", "2a00:1450:4001:80b::200a", "::ffff:142.250.74.10", "100.128.0.1"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }
}
