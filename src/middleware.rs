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
/// allowlist), the client is the rightmost `X-Forwarded-For` entry that is not
/// itself a trusted proxy; if every entry is trusted, the leftmost one. An
/// unparseable entry on the way, or no entry at all, means the socket peer.
/// An untrusted peer is always used as-is. Falls back to `127.0.0.1` when no
/// `ConnectInfo` is present, as in unit tests using `oneshot`.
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
            client_from_forwarded_for(req.headers(), &allow_ips).unwrap_or(peer)
        }
        Some(peer) => peer,
        None => IpAddr::V4(Ipv4Addr::LOCALHOST),
    };

    req.extensions_mut().insert(ResolvedClientIp(client_ip));
    next.run(req).await
}

/// Walks every `X-Forwarded-For` entry right to left, across all header lines,
/// and returns the first one not in `trusted`; the leftmost entry when all are.
/// `None` on a missing header, a non-UTF-8 line, or an entry that is not an IP.
fn client_from_forwarded_for(headers: &HeaderMap, trusted: &[IpNet]) -> Option<IpAddr> {
    let mut leftmost = None;
    for line in headers.get_all("x-forwarded-for").iter().rev() {
        for entry in line.to_str().ok()?.split(',').rev() {
            let ip: IpAddr = entry.trim().parse().ok()?;
            if !trusted.iter().any(|net| net.contains(&ip)) {
                return Some(ip);
            }
            leftmost = Some(ip);
        }
    }
    leftmost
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
