//! The address of the client, also behind a proxy.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use axum::{
    extract::{ConnectInfo, FromRequestParts},
    http::{request::Parts, HeaderMap},
};
use scafra_foundation::ClientAddress;
pub use scafra_foundation::Network;

/// The address that a request came from.
///
/// A proxy that is named in `server.trusted_proxies` is believed when it says
/// who it asks for in `X-Forwarded-For`. The header is ignored from everyone
/// else, because anybody can write it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClientIp(pub IpAddr);

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(client_ip(&parts.extensions))
    }
}

/// Requests in memory, as in tests, come from this computer.
pub(crate) fn client_ip(extensions: &axum::http::Extensions) -> ClientIp {
    let known = extensions.get::<ClientAddress>().map(|known| known.0);
    ClientIp(
        known
            .or_else(|| peer(extensions))
            .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST)),
    )
}

/// The certificate that the client showed, when `server.tls.client_ca` is set.
///
/// It has been checked before the request. A route that takes it answers 401 to
/// a client without one, and `Option<ClientCertificate>` is for both. In a
/// policy the service is a `CurrentUser` when
/// `security.certificates` has its name.
#[cfg(feature = "tls")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientCertificate(pub scafra_foundation::PeerCertificate);

#[cfg(feature = "tls")]
impl std::ops::Deref for ClientCertificate {
    type Target = scafra_foundation::PeerCertificate;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[cfg(feature = "tls")]
impl<S: Send + Sync> FromRequestParts<S> for ClientCertificate {
    type Rejection = axum::response::Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let known = parts.extensions.get().cloned().map(Self);
        known.ok_or_else(|| {
            crate::errors::error_response(scafra_foundation::http_error::HttpError::Unauthorized)
        })
    }
}

#[cfg(feature = "tls")]
impl<S: Send + Sync> axum::extract::OptionalFromRequestParts<S> for ClientCertificate {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> Result<Option<Self>, Self::Rejection> {
        Ok(parts.extensions.get().cloned().map(Self))
    }
}

fn peer(extensions: &axum::http::Extensions) -> Option<IpAddr> {
    extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(address)| address.ip().to_canonical())
}

/// Reads the list from the right: the last proxy wrote the last address, and
/// the first one that is not ours is the client.
pub(crate) fn resolve(
    extensions: &axum::http::Extensions,
    headers: &HeaderMap,
    trusted: &[Network],
) -> ClientIp {
    let mut client = peer(extensions).unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
    if trusted.is_empty() {
        return ClientIp(client);
    }
    let is_trusted = |address: IpAddr| trusted.iter().any(|network| network.contains(address));
    let forwarded = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(|value| value.trim().parse::<IpAddr>())
        .collect::<Vec<_>>();
    for address in forwarded.into_iter().rev() {
        if !is_trusted(client) {
            break;
        }
        let Ok(address) = address else { break };
        client = address.to_canonical();
    }
    ClientIp(client)
}

#[cfg(test)]
mod tests {
    use axum::http::Extensions;

    use super::*;

    fn client(peer: &str, forwarded: &str) -> String {
        let mut extensions = Extensions::new();
        let peer = SocketAddr::new(peer.parse().expect("an address"), 1);
        extensions.insert(ConnectInfo(peer));
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", forwarded.parse().expect("a header"));
        let trusted = ["10.0.0.0/8", "::1"].map(|text| text.parse().expect("a network"));
        resolve(&extensions, &headers, &trusted).0.to_string()
    }

    #[test]
    fn only_known_proxies_are_believed() {
        assert_eq!(client("10.1.2.3", "203.0.113.7"), "203.0.113.7");
        // What the client wrote itself is before what the proxy wrote.
        assert_eq!(client("10.1.2.3", "1.1.1.1, 203.0.113.7"), "203.0.113.7");
        assert_eq!(client("10.1.2.3", "203.0.113.7, 10.9.9.9"), "203.0.113.7");
        assert_eq!(client("::1", "2001:db8::1"), "2001:db8::1");
        assert_eq!(client("198.51.100.1", "203.0.113.7"), "198.51.100.1");
        assert_eq!(client("10.1.2.3", "nonsense"), "10.1.2.3");
    }
}
