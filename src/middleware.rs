//! Request middleware and tracing helpers used by `build_router`.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::HeaderMap;
use axum::middleware::Next;
use axum::response::Response;
use ipnet::IpNet;
use tracing::Span;

/// Resolved client IP, inserted as a request extension by [`resolve_client_ip`].
#[derive(Clone, Copy)]
pub struct ResolvedClientIp(pub IpAddr);

/// Resolve the real client IP and insert it as a [`ResolvedClientIp`] extension.
///
/// If the connecting peer is listed in `allow_ips` (the trusted-proxy
/// allowlist), the leftmost `X-Forwarded-For` entry is used; otherwise the
/// socket peer IP. Falls back to `127.0.0.1` when no `ConnectInfo` is present,
/// as in unit tests using `oneshot`.
pub async fn resolve_client_ip(
    State(allow_ips): State<Arc<Vec<IpNet>>>,
    mut req: Request,
    next: Next,
) -> Response {
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.ip());
    let client_ip = match peer {
        Some(peer) if allow_ips.iter().any(|net| net.contains(&peer)) => {
            leftmost_forwarded_for(req.headers()).unwrap_or(peer)
        }
        Some(peer) => peer,
        None => IpAddr::V4(Ipv4Addr::LOCALHOST),
    };

    req.extensions_mut().insert(ResolvedClientIp(client_ip));
    next.run(req).await
}

/// The leftmost `X-Forwarded-For` entry, if it parses as an IP address.
fn leftmost_forwarded_for(headers: &HeaderMap) -> Option<IpAddr> {
    headers
        .get("x-forwarded-for")?
        .to_str()
        .ok()?
        .split(',')
        .next()?
        .trim()
        .parse()
        .ok()
}

/// Span factory for `TraceLayer`: one span per request with method, URI and the
/// already-resolved client IP.
///
/// `/health` never reaches this; it is registered outside the traced router.
pub fn make_request_span(req: &Request) -> Span {
    let client_ip = req
        .extensions()
        .get::<ResolvedClientIp>()
        .map(|r| r.0.to_string())
        .unwrap_or_else(|| "-".to_string());
    tracing::info_span!(
        "request",
        method = %req.method(),
        uri = %req.uri(),
        client_ip = %client_ip,
    )
}

/// Response logger for `TraceLayer`: logs status and latency at INFO.
///
/// Used instead of `DefaultOnResponse`, which emits under the
/// `tower_http::trace` target — filtered out by the default `RUST_LOG` fallback
/// (`blaue_tonne_rust=info`).
pub(crate) fn log_response(res: &Response, latency: Duration, _span: &Span) {
    tracing::info!(
        status = res.status().as_u16(),
        latency_ms = latency.as_millis(),
        "response sent"
    );
}
