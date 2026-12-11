use std::net::SocketAddr;
use std::sync::Arc;

use axum::{
    Extension, Router,
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode},
    middleware::from_fn_with_state,
    response::Response,
    routing::get,
};
use http_body_util::BodyExt;
use ipnet::IpNet;
use tower::ServiceExt;
use tracing::Level;

use blaue_tonne_rust::ResolvedClientIp;
use blaue_tonne_rust::config::parse_forwarded_allow_ips;
use blaue_tonne_rust::index::DistrictIndex;
use blaue_tonne_rust::middleware::{make_request_span, resolve_client_ip};
use blaue_tonne_rust::{AppState, build_router};

mod common;

// --- resolve_client_ip, via a mini-router that echoes the resolved IP ---

async fn echo_ip(Extension(ip): Extension<ResolvedClientIp>) -> String {
    ip.0.to_string()
}

fn router(allow: Vec<IpNet>) -> Router {
    let allow = Arc::new(allow);
    Router::new()
        .route("/", get(echo_ip))
        .layer(from_fn_with_state(allow, resolve_client_ip))
}

async fn body_to_string(response: Response) -> String {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn ip(s: &str) -> IpNet {
    s.parse::<std::net::IpAddr>().unwrap().into()
}

#[tokio::test]
async fn test_resolve_ip_no_connect_info_falls_back_to_localhost() {
    let response = router(vec![])
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(body_to_string(response).await, "127.0.0.1");
}

#[tokio::test]
async fn test_resolve_ip_trusted_proxy_uses_rightmost_untrusted_xff() {
    let peer: SocketAddr = "10.0.0.1:5000".parse().unwrap();
    let response = router(vec![ip("10.0.0.1")])
        .oneshot(
            Request::builder()
                .uri("/")
                .header("x-forwarded-for", "1.2.3.4, 5.6.7.8")
                .extension(ConnectInfo(peer))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(body_to_string(response).await, "5.6.7.8");
}

#[tokio::test]
async fn test_resolve_ip_skips_trusted_hops_in_xff() {
    let peer: SocketAddr = "10.0.0.1:5000".parse().unwrap();
    let response = router(vec!["10.0.0.0/8".parse().unwrap()])
        .oneshot(
            Request::builder()
                .uri("/")
                .header("x-forwarded-for", "6.6.6.6, 1.2.3.4, 10.0.0.2")
                .extension(ConnectInfo(peer))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(body_to_string(response).await, "1.2.3.4");
}

#[tokio::test]
async fn test_resolve_ip_reads_every_xff_header_line() {
    let peer: SocketAddr = "10.0.0.1:5000".parse().unwrap();
    let response = router(vec![ip("10.0.0.1")])
        .oneshot(
            Request::builder()
                .uri("/")
                .header("x-forwarded-for", "1.2.3.4")
                .header("x-forwarded-for", "5.6.7.8")
                .extension(ConnectInfo(peer))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(body_to_string(response).await, "5.6.7.8");
}

#[tokio::test]
async fn test_resolve_ip_untrusted_proxy_uses_peer() {
    let peer: SocketAddr = "10.0.0.1:5000".parse().unwrap();
    // The allowlist does not contain the peer → XFF is ignored.
    let response = router(vec![ip("192.168.0.1")])
        .oneshot(
            Request::builder()
                .uri("/")
                .header("x-forwarded-for", "1.2.3.4")
                .extension(ConnectInfo(peer))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(body_to_string(response).await, "10.0.0.1");
}

#[tokio::test]
async fn test_resolve_ip_trusted_proxy_broken_xff_falls_back_to_peer() {
    let peer: SocketAddr = "10.0.0.1:5000".parse().unwrap();
    let response = router(vec![ip("10.0.0.1")])
        .oneshot(
            Request::builder()
                .uri("/")
                .header("x-forwarded-for", "garbage-not-an-ip")
                .extension(ConnectInfo(peer))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(body_to_string(response).await, "10.0.0.1");
}

#[tokio::test]
async fn test_resolve_ip_trusted_via_cidr() {
    let peer: SocketAddr = "10.5.6.7:5000".parse().unwrap();
    let response = router(vec!["10.0.0.0/8".parse().unwrap()])
        .oneshot(
            Request::builder()
                .uri("/")
                .header("x-forwarded-for", "9.9.9.9")
                .extension(ConnectInfo(peer))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(body_to_string(response).await, "9.9.9.9");
}

#[tokio::test]
async fn test_resolve_ip_star_trusts_any_peer() {
    // `*` is expanded by `parse_forwarded_allow_ips`, so this is the only thing
    // proving the expansion reaches the middleware — which has no `*` case.
    for (peer, forwarded) in [
        ("203.0.113.9:5000", "1.2.3.4"),
        ("[2001:db8::5]:5000", "1.2.3.4"),
    ] {
        let peer: SocketAddr = peer.parse().unwrap();
        let response = router(parse_forwarded_allow_ips("*"))
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header("x-forwarded-for", forwarded)
                    .extension(ConnectInfo(peer))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(body_to_string(response).await, forwarded, "peer {peer}");
    }
}

// --- make_request_span ---

#[test]
fn test_make_request_span_is_info() {
    common::init_global_tracing();
    let req = Request::builder()
        .uri("/lk_rosenheim")
        .body(Body::empty())
        .unwrap();
    let span = make_request_span(&req);
    assert_eq!(span.metadata().unwrap().level(), &Level::INFO);
}

// --- /health is registered outside the traced router and produces no span ---

/// One recorded event: the target it was emitted under and its message.
#[derive(Clone, Debug, PartialEq)]
struct RecordedEvent {
    target: String,
    message: String,
}

/// Records "request" spans and every event emitted while this is the active
/// subscriber.
#[derive(Clone, Default)]
struct TraceRecorder {
    spans: Arc<std::sync::atomic::AtomicUsize>,
    events: Arc<std::sync::Mutex<Vec<RecordedEvent>>>,
}

impl TraceRecorder {
    fn span_count(&self) -> usize {
        self.spans.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn events(&self) -> Vec<RecordedEvent> {
        self.events.lock().unwrap().clone()
    }
}

/// Pulls the `message` field out of an event.
#[derive(Default)]
struct MessageVisitor(String);

impl tracing::field::Visit for MessageVisitor {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for TraceRecorder {
    fn on_new_span(
        &self,
        attrs: &tracing::span::Attributes<'_>,
        _id: &tracing::span::Id,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        if attrs.metadata().name() == "request" {
            self.spans
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut visitor = MessageVisitor::default();
        event.record(&mut visitor);
        self.events.lock().unwrap().push(RecordedEvent {
            target: event.metadata().target().to_string(),
            message: visitor.0,
        });
    }
}

/// Drives one request with `recorder` installed as the thread-local subscriber.
///
/// `set_default` is thread-local and `#[tokio::test]` is current-thread, so only
/// URIs whose handling stays on the calling thread are recorded.
async fn record_trace(uri: &str) -> TraceRecorder {
    use tracing_subscriber::layer::SubscriberExt;

    // Tests run in parallel, so no other test can be relied on to have called
    // this first.
    common::init_global_tracing();

    let recorder = TraceRecorder::default();
    let subscriber = tracing_subscriber::registry().with(recorder.clone());
    let _guard = tracing::subscriber::set_default(subscriber);

    let app = build_router(
        AppState::from_indexes(DistrictIndex::default(), DistrictIndex::default()),
        vec![],
    );
    let response = app
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "{uri} did not return 200"
    );

    recorder
}

#[tokio::test]
async fn test_health_produces_no_request_span() {
    assert_eq!(record_trace("/health").await.span_count(), 0);
}

#[tokio::test]
async fn test_traced_route_produces_a_request_span() {
    // Control for the test above, which would also pass with tracing broken
    // everywhere.
    assert_eq!(record_trace("/docs/openapi.json").await.span_count(), 1);
}

#[tokio::test]
async fn test_response_is_logged_under_this_crates_target() {
    // tower-http's DefaultOnResponse emits under the `tower_http` target, which
    // the default RUST_LOG fallback in main.rs (`blaue_tonne_rust=info`) filters
    // out. Swapping middleware::log_response for it passes every other test.
    let events = record_trace("/docs/openapi.json").await.events();

    // Matched on the response event specifically, so an unrelated log line added
    // later cannot satisfy this.
    assert!(
        events
            .iter()
            .any(|e| e.target.starts_with("blaue_tonne_rust") && e.message == "response sent"),
        "no \"response sent\" event under this crate's target, got: {events:?}"
    );
}
