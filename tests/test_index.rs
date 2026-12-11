//! Building the index at startup: every fault involving the plan source, and
//! the rule that the process either serves a complete index or refuses to start.

use axum::http::StatusCode;

use blaue_tonne_rust::cache::PdfCache;
use blaue_tonne_rust::config::Plans;
use blaue_tonne_rust::errors::PlanError;
use blaue_tonne_rust::index::{DistrictIndex, build_index};
use blaue_tonne_rust::pdf_parser::{Area, index_districts};
use blaue_tonne_rust::{AppState, MAX_PDF_BYTES};

mod common;
use common::{
    EventRecorder, blank_pdf_bytes, body_to_json, fixture_pdf_bytes, get, key, mock_fixture,
    mock_pdf, plan_fixture_bytes, stadt_fixture_bytes,
};

// --- Happy path ---

#[tokio::test]
async fn test_index_is_built_from_the_fetched_plan() {
    let mut server = mockito::Server::new_async().await;
    let _mock = mock_fixture(&mut server, "/schedule.pdf").await;

    let index = build_index(
        Area::Landkreis,
        &[format!("{}/schedule.pdf", server.url())],
        &PdfCache::disabled(),
    )
    .await
    .expect("the fixture plan must index");

    assert!(
        index
            .lookup(&key("Kolbermoor"))
            .is_some_and(|d| !d.is_empty())
    );
    assert!(
        index
            .lookup(&key("BadAibling"))
            .is_some_and(|d| !d.is_empty())
    );
    assert!(index.lookup(&key("NonExistentDistrict")).is_none());

    assert_eq!(
        index.len(),
        50,
        "the 50 fixture districts (DISTRICTS in test_pdf_parser.rs)"
    );
}

// --- The source is read once ---

#[tokio::test]
async fn test_the_source_is_read_once_and_never_again() {
    let mut server = mockito::Server::new_async().await;
    let mock = mock_fixture(&mut server, "/schedule.pdf").await.expect(1);

    let state = AppState::from_indexes(
        build_index(
            Area::Landkreis,
            &[format!("{}/schedule.pdf", server.url())],
            &PdfCache::disabled(),
        )
        .await
        .expect("the fixture plan must index"),
        DistrictIndex::default(),
    );

    for name in ["Nirgendwo", "xyzzy", "Kolbermoor", "42", "Nirgendwo"] {
        let response = get(state.clone(), &format!("/lk_rosenheim?district={name}")).await;
        assert!(
            response.status() == StatusCode::OK || response.status() == StatusCode::NOT_FOUND,
            "district {name:?} answered {}",
            response.status()
        );
    }

    // Exactly one fetch, for five requests of which four miss.
    mock.assert_async().await;
}

// --- Faults that refuse the start ---
//
// Each asserts on the internal detail as well as the variant: the detail is the
// only thing that says which guard fired.

#[tokio::test]
async fn test_upstream_server_error_refuses_to_start() {
    let mut server = mockito::Server::new_async().await;
    let _mock = server
        .mock("GET", "/broken.pdf")
        .with_status(500)
        .create_async()
        .await;

    let result = build_index(
        Area::Landkreis,
        &[format!("{}/broken.pdf", server.url())],
        &PdfCache::disabled(),
    )
    .await;
    assert!(
        matches!(result, Err(PlanError::Failed(ref d)) if d.contains("500")),
        "expected an upstream fault, got: {result:?}"
    );
}

#[tokio::test]
async fn test_wrong_content_type_refuses_to_start() {
    let mut server = mockito::Server::new_async().await;
    let _mock = server
        .mock("GET", "/fake.pdf")
        .with_status(200)
        .with_header("content-type", "text/html")
        .with_body("<html>not a pdf</html>")
        .create_async()
        .await;

    let result = build_index(
        Area::Landkreis,
        &[format!("{}/fake.pdf", server.url())],
        &PdfCache::disabled(),
    )
    .await;
    assert!(
        matches!(result, Err(PlanError::Failed(ref d)) if d.contains("text/html")),
        "expected the content-type guard to reject, got: {result:?}"
    );
}

// A plan URL not pointing at a .pdf path is rejected while `plans.yaml` is read:
// `test_load_plans_rejects_non_pdf_url` in `test_config.rs` owns that.

#[tokio::test]
async fn test_unreachable_host_refuses_to_start() {
    // ".invalid" never resolves (RFC 2606) → an immediate send error rather than
    // a 30 s timeout.
    let result = build_index(
        Area::Landkreis,
        &["http://nonexistent.invalid/schedule.pdf".to_string()],
        &PdfCache::disabled(),
    )
    .await;
    assert!(
        matches!(result, Err(PlanError::Failed(_))),
        "expected a transport fault, got: {result:?}"
    );
}

#[tokio::test]
async fn test_corrupt_pdf_refuses_to_start() {
    // Downloads fine, but the bytes are not a PDF. No variant separates "could
    // not fetch" from "could not read", so the assertion is on the message.
    let mut server = mockito::Server::new_async().await;
    let _mock = mock_pdf(&mut server, "/corrupt.pdf", "not actually a pdf").await;

    let result = build_index(
        Area::Landkreis,
        &[format!("{}/corrupt.pdf", server.url())],
        &PdfCache::disabled(),
    )
    .await;
    assert!(
        matches!(&result, Err(PlanError::Failed(d)) if d.contains("cross-reference") && d.contains("/corrupt.pdf")),
        "expected the parse to fail, naming the plan, got: {result:?}"
    );
}

// --- The download size cap ---
//
// Two independent guards, one test each: a fixed body only ever reaches the
// Content-Length pre-check, because mockito sets the header and the read loop
// never sees an oversized accumulation. Both produce `PlanError::Failed`, so the
// assertions are on the message.

#[tokio::test]
async fn test_oversized_pdf_content_length_refuses_to_start() {
    let mut server = mockito::Server::new_async().await;
    let _mock = mock_pdf(&mut server, "/huge.pdf", vec![b'x'; MAX_PDF_BYTES + 1]).await;

    let result = build_index(
        Area::Landkreis,
        &[format!("{}/huge.pdf", server.url())],
        &PdfCache::disabled(),
    )
    .await;
    assert!(
        matches!(result, Err(PlanError::Failed(ref d)) if d.contains("advertises")),
        "expected the content-length pre-check to reject, got: {result:?}"
    );
}

#[tokio::test]
async fn test_oversized_chunked_pdf_refuses_to_start() {
    // Chunked transfer → no Content-Length, so only the in-loop cap can fire.
    let mut server = mockito::Server::new_async().await;
    let _mock = server
        .mock("GET", "/huge.pdf")
        .with_status(200)
        .with_header("content-type", "application/pdf")
        .with_chunked_body(|w| {
            let chunk = vec![b'x'; 1024 * 1024];
            // One MiB past the cap, so the limit is crossed mid-stream.
            for _ in 0..(MAX_PDF_BYTES / chunk.len()) + 1 {
                w.write_all(&chunk)?;
            }
            Ok(())
        })
        .create_async()
        .await;

    let result = build_index(
        Area::Landkreis,
        &[format!("{}/huge.pdf", server.url())],
        &PdfCache::disabled(),
    )
    .await;
    assert!(
        matches!(result, Err(PlanError::Failed(ref d)) if d.contains("exceeds the")),
        "expected the in-loop cap to reject, got: {result:?}"
    );
}

// --- A retired plan (upstream 404) is skipped, not fatal ---

#[tokio::test]
async fn test_retired_plan_is_skipped_with_a_warning() {
    let mut server = mockito::Server::new_async().await;
    let _gone = server
        .mock("GET", "/last-year.pdf")
        .with_status(404)
        .create_async()
        .await;
    let _current = mock_fixture(&mut server, "/this-year.pdf").await;

    let (recorder, _guard) = EventRecorder::install();
    let index = build_index(
        Area::Landkreis,
        &[
            format!("{}/last-year.pdf", server.url()),
            format!("{}/this-year.pdf", server.url()),
        ],
        &PdfCache::disabled(),
    )
    .await
    .expect("a retired plan must not keep the service from starting");

    assert!(index.lookup(&key("Kolbermoor")).is_some());

    let warnings = recorder.at(tracing::Level::WARN);
    assert!(
        warnings.iter().any(|w| w.contains("gone upstream")),
        "the skipped plan was not logged, got: {warnings:?}"
    );
}

// --- ...but indexing no plan at all is fatal ---

#[tokio::test]
async fn test_only_plan_retired_refuses_to_start() {
    let mut server = mockito::Server::new_async().await;
    let _gone = server
        .mock("GET", "/last-year.pdf")
        .with_status(404)
        .create_async()
        .await;

    let result = build_index(
        Area::Landkreis,
        &[format!("{}/last-year.pdf", server.url())],
        &PdfCache::disabled(),
    )
    .await;
    assert!(
        matches!(result, Err(PlanError::Failed(ref d)) if d.contains("none of the 1")),
        "a retired-only config must not start, got: {result:?}"
    );
}

#[tokio::test]
async fn test_no_plans_refuses_to_start() {
    let result = build_index(Area::Landkreis, &[], &PdfCache::disabled()).await;
    assert!(
        matches!(result, Err(PlanError::Failed(ref d)) if d.contains("none of the 0")),
        "an empty plans.yaml must not start, got: {result:?}"
    );
}

// ...and so is a plan that reads fine but holds no table: a re-rendered PDF the
// row shape no longer matches would otherwise start a process that answers 404
// for every name in the county.
#[tokio::test]
async fn test_a_plan_without_districts_refuses_to_start() {
    let mut server = mockito::Server::new_async().await;
    let _mock = mock_pdf(&mut server, "/blank.pdf", blank_pdf_bytes()).await;

    let result = build_index(
        Area::Landkreis,
        &[format!("{}/blank.pdf", server.url())],
        &PdfCache::disabled(),
    )
    .await;
    assert!(
        matches!(result, Err(PlanError::Failed(ref d)) if d.contains("no districts")),
        "a plan without a district table must not start, got: {result:?}"
    );
}

// --- Every plan is merged, not just the first ---

#[tokio::test]
async fn test_dates_from_several_plans_are_concatenated() {
    let from_one_plan = index_districts(&fixture_pdf_bytes())
        .expect("fixture must parse")
        .remove(&key("Vogtareuth"))
        .expect("the fixture must carry Vogtareuth")
        .dates
        .len();

    let mut server = mockito::Server::new_async().await;
    let _mock = mock_fixture(&mut server, "/schedule.pdf").await.expect(2);

    // The same PDF configured twice: both plans are read, and the second one's
    // dates are appended rather than merged away.
    let url = format!("{}/schedule.pdf", server.url());
    let index = build_index(Area::Landkreis, &[url.clone(), url], &PdfCache::disabled())
        .await
        .expect("both plans must index");

    assert_eq!(
        index.lookup(&key("Vogtareuth")).map(<[_]>::len),
        Some(from_one_plan * 2)
    );
}

#[tokio::test]
async fn test_last_and_next_years_plans_are_served_in_plan_order() {
    let dates_of = |year| {
        index_districts(&plan_fixture_bytes(year))
            .expect("fixture must parse")
            .remove(&key("Albaching"))
            .expect("every fixture carries Albaching")
            .dates
    };
    let expected = [dates_of(2026), dates_of(2027)].concat();

    let mut server = mockito::Server::new_async().await;
    let mut mocks = Vec::new();
    for year in [2026, 2027] {
        mocks.push(
            mock_pdf(
                &mut server,
                &format!("/{year}.pdf"),
                plan_fixture_bytes(year),
            )
            .await,
        );
    }

    let index = build_index(
        Area::Landkreis,
        &[
            format!("{}/2026.pdf", server.url()),
            format!("{}/2027.pdf", server.url()),
        ],
        &PdfCache::disabled(),
    )
    .await
    .expect("both plans must index");

    let served = index
        .lookup(&key("Albaching"))
        .expect("Albaching must be indexed");
    assert_eq!(served, expected.as_slice());
    // Plans configured in chronological order keep the answer sorted across the
    // year boundary.
    assert!(served.windows(2).all(|w| w[0] < w[1]), "{served:?}");
}

// --- A plan URL may carry a query string: the `.pdf` check looks at the path ---

#[tokio::test]
async fn test_plan_url_with_query_string_is_fetched() {
    let mut server = mockito::Server::new_async().await;
    let _mock = mock_fixture(&mut server, "/schedule.pdf?v=2").await;

    let state = AppState::from_indexes(
        build_index(
            Area::Landkreis,
            &[format!("{}/schedule.pdf?v=2", server.url())],
            &PdfCache::disabled(),
        )
        .await
        .expect("a query string must not disqualify a plan URL"),
        DistrictIndex::default(),
    );

    let response = get(state, "/lk_rosenheim?district=Kolbermoor").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!body_to_json(response).await.as_array().unwrap().is_empty());
}

// --- Both areas ---

#[tokio::test]
async fn test_both_areas_are_built_and_served() {
    let mut server = mockito::Server::new_async().await;
    let _lk = mock_pdf(&mut server, "/lk.pdf", plan_fixture_bytes(2026)).await;
    let _stadt = mock_pdf(&mut server, "/stadt.pdf", stadt_fixture_bytes(2026)).await;

    let plans = Plans {
        landkreis: vec![format!("{}/lk.pdf", server.url())],
        stadt: vec![format!("{}/stadt.pdf", server.url())],
    };
    let state = AppState::build(&plans, &PdfCache::disabled())
        .await
        .expect("both areas must index");

    let response = get(state.clone(), "/lk_rosenheim?district=Kolbermoor").await;
    assert_eq!(response.status(), StatusCode::OK);

    let response = get(state, "/rosenheim?zone=3").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_to_json(response).await.as_array().unwrap().len(), 13);
}

#[tokio::test]
async fn test_a_stadt_area_without_plans_refuses_to_start() {
    let mut server = mockito::Server::new_async().await;
    let _lk = mock_fixture(&mut server, "/lk.pdf").await;

    let plans = Plans {
        landkreis: vec![format!("{}/lk.pdf", server.url())],
        stadt: vec![],
    };
    let result = AppState::build(&plans, &PdfCache::disabled()).await;

    assert!(
        matches!(&result, Err(PlanError::Failed(d)) if d.contains("none of the 0 configured stadt")),
        "{:?}",
        result.err()
    );
}
