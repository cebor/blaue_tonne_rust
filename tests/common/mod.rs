//! Helpers shared by the integration test binaries. Each binary uses a different
//! subset, hence the blanket `allow(dead_code)`.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::{body::Body, http::Request, response::Response};
use bytes::Bytes;
use http_body_util::BodyExt;
use tower::ServiceExt;

use blaue_tonne_rust::index::DistrictIndex;
use blaue_tonne_rust::pdf_parser::{DistrictKey, index_districts, index_zones};
use blaue_tonne_rust::{AppState, build_router};

/// The key for a district name a test spells out; panics on a name with no key.
pub fn key(name: &str) -> DistrictKey {
    DistrictKey::new(name).expect("test district names are not blank")
}

/// Registers a mock serving `body` as a PDF at `path`.
pub async fn mock_pdf(
    server: &mut mockito::ServerGuard,
    path: &str,
    body: impl AsRef<[u8]>,
) -> mockito::Mock {
    server
        .mock("GET", path)
        .with_status(200)
        .with_header("content-type", "application/pdf")
        .with_body(body)
        .create_async()
        .await
}

/// Registers a mock serving the fixture PDF at `path`.
pub async fn mock_fixture(server: &mut mockito::ServerGuard, path: &str) -> mockito::Mock {
    mock_pdf(server, path, fixture_pdf_bytes()).await
}

/// A uniquely-named path under the system temp dir, not created.
pub fn unique_temp_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "blaue_tonne_test_{}_{}_{}",
        name,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

/// A uniquely-named directory under the system temp dir, created empty.
///
/// The name carries pid and timestamp because tests run in parallel and share
/// the temp dir. No `tempfile` dependency; the caller removes it when done.
pub fn temp_dir(name: &str) -> PathBuf {
    let path = unique_temp_path(name);
    std::fs::create_dir_all(&path).expect("create temp dir");
    path
}

fn fixture_bytes(file: &str) -> Bytes {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(file);
    Bytes::from(std::fs::read(&path).expect("fixture PDF not found"))
}

/// The committed plan of `year`, `tests/fixtures/lk_rosenheim_{year}.pdf`.
pub fn plan_fixture_bytes(year: u16) -> Bytes {
    fixture_bytes(&format!("lk_rosenheim_{year}.pdf"))
}

/// The committed Stadt plan of `year`, `tests/fixtures/stadt_rosenheim_{year}.pdf`.
pub fn stadt_fixture_bytes(year: u16) -> Bytes {
    fixture_bytes(&format!("stadt_rosenheim_{year}.pdf"))
}

pub fn fixture_pdf_bytes() -> Bytes {
    plan_fixture_bytes(2026)
}

/// A minimal, valid one-page PDF: it parses, and carries no district table.
///
/// Built here rather than committed as a fixture — the xref offsets are computed
/// while the objects are assembled, so there is nothing to keep in sync.
pub fn blank_pdf_bytes() -> Bytes {
    const OBJECTS: [&str; 3] = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>",
    ];

    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::with_capacity(OBJECTS.len());

    for (i, body) in OBJECTS.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.push_str(&format!("{} 0 obj\n{body}\nendobj\n", i + 1));
    }

    let xref_offset = pdf.len();
    let size = OBJECTS.len() + 1;
    pdf.push_str(&format!("xref\n0 {size}\n0000000000 65535 f \n"));
    for offset in offsets {
        pdf.push_str(&format!("{offset:010} 00000 n \n"));
    }
    pdf.push_str(&format!(
        "trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n"
    ));

    Bytes::from(pdf)
}

/// The index the startup path would produce for the fixture plan, without going
/// through the network.
pub fn fixture_index() -> DistrictIndex {
    let parsed = index_districts(&fixture_pdf_bytes()).expect("fixture must parse");
    DistrictIndex::from_pairs(parsed.into_values().map(|d| (d.name, d.dates)))
}

/// The zone index the startup path would produce for the 2026 Stadt plan.
pub fn stadt_fixture_index() -> DistrictIndex {
    let parsed = index_zones(&stadt_fixture_bytes(2026)).expect("Stadt fixture must parse");
    DistrictIndex::from_pairs(parsed.into_values().map(|d| (d.name, d.dates)))
}

pub fn state_from_fixture() -> AppState {
    AppState::from_indexes(fixture_index(), stadt_fixture_index())
}

pub async fn body_to_json(response: Response) -> serde_json::Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

pub async fn get(state: AppState, path: &str) -> Response {
    let app = build_router(state, vec![]);
    app.oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        .await
        .unwrap()
}

// --- Log capture ---

/// One recorded log event, flattened to `level` plus the concatenated text of
/// every field — the `error` field matters as much as `message`.
#[derive(Clone, Debug)]
struct LoggedEvent {
    level: tracing::Level,
    text: String,
}

#[derive(Clone, Default)]
pub struct EventRecorder(Arc<Mutex<Vec<LoggedEvent>>>);

static INIT: std::sync::Once = std::sync::Once::new();

/// Installs a permissive global subscriber, once per test binary.
///
/// Required for the thread-local recorder below to see anything: `tracing`
/// caches each callsite's `Interest` globally, and with no global subscriber it
/// is computed against `NoSubscriber` and cached as "never".
pub fn init_global_tracing() {
    INIT.call_once(|| {
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_test_writer()
            .init();
    });
}

impl EventRecorder {
    /// Installs the recorder for the current thread. The returned guard must be
    /// held for as long as events should be captured.
    ///
    /// Thread-local, and `#[tokio::test]` is current-thread, so nothing logged
    /// inside the `spawn_blocking` parse is recorded.
    pub fn install() -> (Self, tracing::subscriber::DefaultGuard) {
        use tracing_subscriber::layer::SubscriberExt;
        init_global_tracing();
        let recorder = Self::default();
        let guard =
            tracing::subscriber::set_default(tracing_subscriber::registry().with(recorder.clone()));
        (recorder, guard)
    }

    pub fn at(&self, level: tracing::Level) -> Vec<String> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.level == level)
            .map(|e| e.text.clone())
            .collect()
    }
}

#[derive(Default)]
struct FieldCollector(String);

impl tracing::field::Visit for FieldCollector {
    fn record_debug(&mut self, _field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0.push_str(&format!("{value:?} "));
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for EventRecorder {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut fields = FieldCollector::default();
        event.record(&mut fields);
        self.0.lock().unwrap().push(LoggedEvent {
            level: *event.metadata().level(),
            text: fields.0,
        });
    }
}
