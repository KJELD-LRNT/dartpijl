//! Client IP resolution behind a reverse proxy, the admin network guard and
//! the rate-limit key extractor.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::extract::connect_info::MockConnectInfo;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::HeaderMap;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use ipnet::IpNet;
use tower_governor::GovernorError;
use tower_governor::key_extractor::KeyExtractor;

use crate::error::AppError;
use crate::state::AppState;

/// Determine the real client IP.
///
/// `X-Forwarded-For` is only honoured when the TCP peer is a trusted proxy.
/// The header is walked from right to left and the first address that is not
/// itself a trusted proxy is the client; anything further left is
/// client-supplied and cannot be trusted.
pub fn client_ip(peer: IpAddr, headers: &HeaderMap, trusted_proxies: &[IpNet]) -> IpAddr {
    let is_trusted = |ip: &IpAddr| trusted_proxies.iter().any(|net| net.contains(ip));
    if !is_trusted(&peer) {
        return peer;
    }
    let forwarded = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|s| s.trim().parse::<IpAddr>().ok())
        .collect::<Vec<_>>();
    forwarded
        .into_iter()
        .rev()
        .find(|ip| !is_trusted(ip))
        .unwrap_or(peer)
}

fn peer_ip<B>(req: &axum::http::Request<B>) -> Option<IpAddr> {
    let extensions = req.extensions();
    extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| addr.ip())
        // Tests inject the peer address with `MockConnectInfo`.
        .or_else(|| {
            extensions
                .get::<MockConnectInfo<SocketAddr>>()
                .map(|MockConnectInfo(addr)| addr.ip())
        })
}

/// Extractor: the real client IP (see [`client_ip`]).
pub struct ClientIp(pub IpAddr);

impl axum::extract::FromRequestParts<AppState> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(addr)| addr.ip())
            .or_else(|| {
                parts
                    .extensions
                    .get::<MockConnectInfo<SocketAddr>>()
                    .map(|MockConnectInfo(addr)| addr.ip())
            })
            .unwrap_or(IpAddr::from([0, 0, 0, 0]));
        Ok(Self(client_ip(
            peer,
            &parts.headers,
            &state.config.trusted_proxies,
        )))
    }
}

/// Marks requests that arrived on the admin listener (`admin_bind`), which
/// only `tailscale serve` (or an SSH tunnel) can reach.
#[derive(Debug, Clone, Copy)]
pub struct AdminListener;

/// Middleware: only requests on the admin listener or from `admin_subnets`
/// may pass, unless `admin_public` is on. Others get a 404 so the admin area
/// does not advertise itself. `AdminUser` (is_admin) is checked either way.
pub async fn require_admin_network(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    if state.config.admin_public || req.extensions().get::<AdminListener>().is_some() {
        return next.run(req).await;
    }
    let Some(peer) = peer_ip(&req) else {
        return AppError::NotFound.into_response();
    };
    let ip = client_ip(peer, req.headers(), &state.config.trusted_proxies);
    if state
        .config
        .admin_subnets
        .iter()
        .any(|net| net.contains(&ip))
    {
        next.run(req).await
    } else {
        tracing::warn!(%ip, path = %req.uri().path(), "admin request from outside admin network");
        AppError::NotFound.into_response()
    }
}

/// Rate-limit key: the real client IP, proxy-aware.
#[derive(Debug, Clone)]
pub struct ClientIpKeyExtractor {
    pub trusted_proxies: Arc<Vec<IpNet>>,
}

impl KeyExtractor for ClientIpKeyExtractor {
    type Key = IpAddr;

    fn extract<T>(&self, req: &axum::http::Request<T>) -> Result<Self::Key, GovernorError> {
        let peer = peer_ip(req).ok_or(GovernorError::UnableToExtractKey)?;
        Ok(client_ip(peer, req.headers(), &self.trusted_proxies))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn nets(list: &[&str]) -> Vec<IpNet> {
        list.iter().map(|s| s.parse().expect("valid net")).collect()
    }

    fn headers(xff: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(
            "x-forwarded-for",
            HeaderValue::from_str(xff).expect("valid"),
        );
        h
    }

    #[test]
    fn untrusted_peer_ignores_header() {
        let ip = client_ip(
            "203.0.113.9".parse().expect("ip"),
            &headers("100.64.0.1"),
            &nets(&["10.0.0.2/32"]),
        );
        assert_eq!(ip, "203.0.113.9".parse::<IpAddr>().expect("ip"));
    }

    #[test]
    fn trusted_peer_uses_rightmost_untrusted() {
        let ip = client_ip(
            "10.0.0.2".parse().expect("ip"),
            &headers("100.64.0.1, 198.51.100.7"),
            &nets(&["10.0.0.2/32"]),
        );
        // A client can prepend anything; only the address the proxy saw counts.
        assert_eq!(ip, "198.51.100.7".parse::<IpAddr>().expect("ip"));
    }

    #[test]
    fn trusted_peer_without_header_is_peer() {
        let ip = client_ip(
            "10.0.0.2".parse().expect("ip"),
            &HeaderMap::new(),
            &nets(&["10.0.0.2/32"]),
        );
        assert_eq!(ip, "10.0.0.2".parse::<IpAddr>().expect("ip"));
    }
}
