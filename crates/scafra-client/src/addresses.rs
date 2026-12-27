//! Which addresses may be called.
//!
//! The check is made on the address that the connection goes to, after the
//! name has been looked up. A name that points into the network, or changes
//! between two lookups, is caught too.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use reqwest::{
    dns::{Addrs, Name, Resolve, Resolving},
    redirect::{Attempt, Policy},
};
use url::{Host, Url};

const MOST_REDIRECTS: usize = 5;

/// An address or a redirect was refused.
#[derive(Debug, thiserror::Error)]
#[error("the address is not allowed")]
pub(crate) struct Refused;

/// Whether an address belongs to the public internet. Private networks, this
/// computer, and the addresses where clouds keep their secrets do not.
pub fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_public_v4(address),
        IpAddr::V6(address) => is_public_v6(address),
    }
}

fn is_public_v4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    !(a == 0
        || a >= 224
        || address.is_loopback()
        || address.is_private()
        || address.is_link_local()
        || address.is_documentation()
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 88 && c == 99)
        || (a == 198 && (b == 18 || b == 19)))
}

fn is_public_v6(address: Ipv6Addr) -> bool {
    let parts = address.segments();
    let v4 = |high: u16, low: u16| {
        let ([a, b], [c, d]) = (high.to_be_bytes(), low.to_be_bytes());
        is_public_v4(Ipv4Addr::new(a, b, c, d))
    };
    match parts {
        // Other ways to write an IPv4 address.
        [0, 0, 0, 0, 0, 0xffff, high, low] | [0x64, 0xff9b, 0, 0, 0, 0, high, low] => v4(high, low),
        [0x2002, high, low, ..] => v4(high, low),
        // Teredo, and addresses for documentation and tests.
        [0x2001, 0..=0x01ff | 0x0db8, ..] | [0x3fff, 0..=0x0fff, ..] => false,
        // Everything public so far begins with these three bits.
        [first, ..] => (0x2000..0x4000).contains(&first),
    }
}

/// `api.example.com` or `*.example.com`, which has all names below it.
pub(crate) fn matches(pattern: &str, host: &str) -> bool {
    match pattern.strip_prefix("*.") {
        Some(domain) => host
            .to_ascii_lowercase()
            .strip_suffix(&domain.to_ascii_lowercase())
            .is_some_and(|before| before.len() > 1 && before.ends_with('.')),
        None => pattern.eq_ignore_ascii_case(host),
    }
}

/// What one client may call.
#[derive(Debug, Clone)]
pub(crate) struct Rules {
    pub(crate) public_only: bool,
    /// `None` allows every name.
    pub(crate) hosts: Option<Vec<String>>,
}

impl Rules {
    pub(crate) fn check(&self, url: &Url) -> Result<(), Refused> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(Refused);
        }
        // A name is checked again when it has been looked up. An address that
        // is written as a number is not looked up.
        let written = match url.host() {
            Some(Host::Ipv4(address)) => Some(IpAddr::V4(address)),
            Some(Host::Ipv6(address)) => Some(IpAddr::V6(address)),
            Some(Host::Domain(_)) => None,
            None => return Err(Refused),
        };
        if self.public_only && written.is_some_and(|address| !is_public(address)) {
            return Err(Refused);
        }
        let host = url.host_str().unwrap_or_default();
        match &self.hosts {
            Some(hosts) if !hosts.iter().any(|pattern| matches(pattern, host)) => Err(Refused),
            _ => Ok(()),
        }
    }

    pub(crate) fn redirects(&self) -> Policy {
        let rules = self.clone();
        Policy::custom(move |attempt: Attempt<'_>| {
            let previous = attempt.previous();
            let loses_encryption = attempt.url().scheme() == "http"
                && previous.last().is_some_and(|url| url.scheme() == "https");
            if loses_encryption
                || previous.len() > MOST_REDIRECTS
                || rules.check(attempt.url()).is_err()
            {
                return attempt.error(Refused);
            }
            attempt.follow()
        })
    }
}

/// Looks names up, and leaves out the addresses that are not public.
#[derive(Debug)]
pub(crate) struct PublicNames;

impl Resolve for PublicNames {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let found = found
                .filter(|address| is_public(address.ip()))
                .collect::<Vec<SocketAddr>>();
            if found.is_empty() {
                return Err(Refused.into());
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

/// Whether the reason of an error is an address that is not allowed.
pub(crate) fn was_refused(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut next = Some(error);
    while let Some(error) = next {
        if error.is::<Refused>() {
            return true;
        }
        next = error.source();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_inside_the_network_are_known_however_they_are_written() {
        for inside in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "198.18.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::127.0.0.1",
            "64:ff9b::a9fe:a9fe",
            "2002:7f00:1::",
            "2001::1",
            "fd00::1",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
        ] {
            assert!(!is_public(inside.parse().unwrap()), "{inside}");
        }
        for outside in [
            "1.1.1.1",
            "93.184.215.14",
            "2606:4700:4700::1111",
            "::ffff:1.1.1.1",
        ] {
            assert!(is_public(outside.parse().unwrap()), "{outside}");
        }
    }

    #[test]
    fn names_are_compared_as_a_whole() {
        assert!(matches("*.example.com", "api.EXAMPLE.com"));
        assert!(matches("api.example.com", "api.example.com"));
        for other in [
            "example.com",
            "badexample.com",
            ".example.com",
            "example.com.evil.net",
        ] {
            assert!(!matches("*.example.com", other), "{other}");
        }
    }

    #[test]
    fn numbers_and_other_schemes_do_not_get_around_the_rules() {
        let rules = Rules {
            public_only: true,
            hosts: None,
        };
        for address in [
            "http://127.0.0.1/",
            "http://2130706433/",
            "http://0x7f.1/",
            "http://0177.0.0.1/",
            "http://[::1]/",
            "http://[::ffff:169.254.169.254]/latest",
            "file:///etc/passwd",
        ] {
            let url = Url::parse(address).unwrap();
            assert!(rules.check(&url).is_err(), "{address}");
        }
        assert!(rules
            .check(&Url::parse("https://example.com/").unwrap())
            .is_ok());
    }
}
