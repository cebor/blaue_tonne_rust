//! The request path: what a client can observe — a hit, a miss, and a bad
//! parameter. Faults while reading the plans belong to `test_index.rs`.

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use chrono::NaiveDate;
use tower::ServiceExt;

use blaue_tonne_rust::index::DistrictIndex;
use blaue_tonne_rust::{AppState, build_router};

mod common;
use common::{body_to_json, get, state_from_fixture};

// --- Helpers ---

fn fake_dates(district: &str) -> Vec<NaiveDate> {
    match district {
        "Kolbermoor" => vec![
            NaiveDate::from_ymd_opt(2026, 1, 15).unwrap(),
            NaiveDate::from_ymd_opt(2026, 2, 15).unwrap(),
        ],
        "Bad Aibling" => vec![
            NaiveDate::from_ymd_opt(2026, 1, 20).unwrap(),
            NaiveDate::from_ymd_opt(2026, 2, 20).unwrap(),
        ],
        "Prien a. Chiemsee" => vec![
            NaiveDate::from_ymd_opt(2026, 1, 25).unwrap(),
            NaiveDate::from_ymd_opt(2026, 2, 25).unwrap(),
        ],
        "Aschau" => vec![NaiveDate::from_ymd_opt(2026, 1, 10).unwrap()],
        "Bruckmühl 1" => vec![NaiveDate::from_ymd_opt(2026, 1, 11).unwrap()],
        "Feldkirchen 2" => vec![NaiveDate::from_ymd_opt(2026, 1, 12).unwrap()],
        "Raubling 3" => vec![NaiveDate::from_ymd_opt(2026, 1, 13).unwrap()],
        _ => panic!("no fake dates for {district:?}"),
    }
}

/// A state holding exactly the given districts, without touching a PDF.
fn state_with_dates<const N: usize>(entries: [(&str, Vec<NaiveDate>); N]) -> AppState {
    AppState::from_indexes(
        DistrictIndex::from_pairs(entries.map(|(district, dates)| (district.to_string(), dates))),
        DistrictIndex::default(),
    )
}

// --- Health check ---

#[tokio::test]
async fn test_health_check() {
    let response = get(state_from_fixture(), "/health").await;
    assert_eq!(response.status(), StatusCode::OK);

    let body = body_to_json(response).await;
    assert_eq!(body["status"], "healthy");
}

// --- GET / ---

#[tokio::test]
async fn test_root_redirects_to_the_docs() {
    let response = get(state_from_fixture(), "/").await;
    assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(response.headers()["location"], "/docs");
}

// --- GET /lk_rosenheim ---

#[tokio::test]
async fn test_get_dates_valid_district() {
    let state = state_with_dates([("Kolbermoor", fake_dates("Kolbermoor"))]);

    let response = get(state, "/lk_rosenheim?district=Kolbermoor").await;
    assert_eq!(response.status(), StatusCode::OK);

    let body = body_to_json(response).await;
    let arr = body.as_array().unwrap();
    assert_eq!(arr.len(), 2);
    assert!(arr[0].as_str().unwrap().starts_with("2026-01-15"));
}

#[tokio::test]
async fn test_unknown_district_returns_404() {
    let response = get(
        state_from_fixture(),
        "/lk_rosenheim?district=NonExistentDistrict",
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let body = body_to_json(response).await;
    assert_eq!(body["detail"], "District not found");
}

#[tokio::test]
async fn test_missing_district_parameter_returns_400() {
    // 400, not 422: axum 0.8 changed the status for a missing query param.
    let response = get(state_from_fixture(), "/lk_rosenheim").await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // The 400 carries the documented `ErrorDetail` shape rather than axum's own
    // plain-text QueryRejection.
    assert_eq!(
        response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("application/json"),
    );
    let body = body_to_json(response).await;
    assert_eq!(body["detail"], "Invalid or missing query parameter");
}

#[tokio::test]
async fn test_empty_district_returns_400() {
    let response = get(state_from_fixture(), "/lk_rosenheim?district=").await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = body_to_json(response).await;
    assert_eq!(body["detail"], "Invalid or missing query parameter");
}

#[tokio::test]
async fn test_whitespace_only_district_returns_400() {
    let response = get(state_from_fixture(), "/lk_rosenheim?district=%20%20%09").await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

// --- Normalization ---

#[tokio::test]
async fn test_whitespace_variants_resolve_to_the_same_district() {
    let app = build_router(state_from_fixture(), vec![]);

    let mut bodies = Vec::new();
    for spelling in [
        "Bad+Aibling",
        "BadAibling",
        "B+a+d++Aibling",
        "%20Bad%20Aibling%20",
        "bad+aibling",
        "BAD+AIBLING",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/lk_rosenheim?district={spelling}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "spelling {spelling:?}");
        bodies.push(body_to_json(response).await);
    }

    assert!(
        bodies.windows(2).all(|w| w[0] == w[1]),
        "spellings of one district returned different dates: {bodies:?}"
    );
}

#[tokio::test]
async fn test_districts_are_answered_independently() {
    let state = state_with_dates([
        ("Kolbermoor", fake_dates("Kolbermoor")),
        ("Prien a. Chiemsee", fake_dates("Prien a. Chiemsee")),
    ]);
    let app = build_router(state, vec![]);

    let r1 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/lk_rosenheim?district=Kolbermoor")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    let r2 = app
        .oneshot(
            Request::builder()
                .uri("/lk_rosenheim?district=Prien+a.+Chiemsee")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(r1.status(), StatusCode::OK);
    assert_eq!(r2.status(), StatusCode::OK);

    let d1 = body_to_json(r1).await;
    let d2 = body_to_json(r2).await;
    assert_ne!(d1, d2);
}

// --- District names with numbers or non-ASCII characters ---

macro_rules! api_district_test {
    ($name:ident, $district:expr) => {
        #[tokio::test]
        async fn $name() {
            let dates = fake_dates($district);
            let state = state_with_dates([($district, dates)]);
            let encoded = urlencoding::encode($district);
            let response = get(state, &format!("/lk_rosenheim?district={}", encoded)).await;

            assert_eq!(
                response.status(),
                StatusCode::OK,
                "district '{}' failed",
                $district
            );
            let body = body_to_json(response).await;
            assert!(
                !body.as_array().unwrap().is_empty(),
                "no dates for district '{}'",
                $district
            );
        }
    };
}

api_district_test!(test_api_aschau, "Aschau");
api_district_test!(test_api_bruckmuhl_1, "Bruckmühl 1");
api_district_test!(test_api_feldkirchen_2, "Feldkirchen 2");
api_district_test!(test_api_raubling_3, "Raubling 3");

// --- The documented district parameter ---

/// The `enum` of `parameter` on `GET path` in the served spec.
async fn documented_enum(state: AppState, path: &str, parameter: &str) -> Vec<String> {
    let spec = body_to_json(get(state, "/docs/openapi.json").await).await;
    let documented = spec["paths"][path]["get"]["parameters"]
        .as_array()
        .expect("the operation must document its parameters")
        .iter()
        .find(|p| p["name"] == parameter)
        .unwrap_or_else(|| panic!("{parameter} must be documented"));

    documented["schema"]["enum"]
        .as_array()
        .unwrap_or_else(|| panic!("{parameter} must be documented as an enum"))
        .iter()
        .map(|v| v.as_str().expect("enum values are strings").to_string())
        .collect()
}

async fn documented_districts(state: AppState) -> Vec<String> {
    documented_enum(state, "/lk_rosenheim", "district").await
}

async fn json_strings(response: axum::response::Response) -> Vec<String> {
    body_to_json(response)
        .await
        .as_array()
        .expect("a JSON array")
        .iter()
        .map(|v| v.as_str().expect("strings").to_string())
        .collect()
}

#[tokio::test]
async fn test_the_documented_districts_are_the_indexed_ones() {
    // The dropdown /docs offers comes from the index, not from a constant, so
    // it cannot name a district the service would answer 404 for.
    let districts = documented_districts(state_from_fixture()).await;

    assert_eq!(districts.len(), 50);
    assert!(districts.contains(&"Bad Aibling".to_string()));
    assert!(districts.contains(&"Nußdorf am Inn".to_string()));
    assert!(districts.contains(&"Großkarolinenfeld 1".to_string()));
    // Sorted: a dropdown in HashMap order would reshuffle on every start.
    let mut sorted = districts.clone();
    sorted.sort();
    assert_eq!(districts, sorted);
}

#[tokio::test]
async fn test_a_documented_district_is_one_the_service_answers() {
    // The printed name, not the normalized key: what the dropdown offers has to
    // work when "Try it out" sends it back verbatim.
    for district in documented_districts(state_from_fixture()).await {
        let response = get(
            state_from_fixture(),
            &format!("/lk_rosenheim?district={}", urlencoding::encode(&district)),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK, "district {district:?}");
    }
}

#[tokio::test]
async fn test_the_district_list_is_the_documented_one() {
    let response = get(state_from_fixture(), "/lk_rosenheim/districts").await;
    assert_eq!(response.status(), StatusCode::OK);
    let listed: Vec<String> = body_to_json(response)
        .await
        .as_array()
        .expect("the district list must be a JSON array")
        .iter()
        .map(|v| v.as_str().expect("district names are strings").to_string())
        .collect();

    assert_eq!(listed.len(), 50);
    assert_eq!(listed, documented_districts(state_from_fixture()).await);
}

// --- GET /rosenheim ---

#[tokio::test]
async fn test_rosenheim_zone_returns_its_dates() {
    let response = get(state_from_fixture(), "/rosenheim?zone=1").await;
    assert_eq!(response.status(), StatusCode::OK);
    let dates = json_strings(response).await;

    assert_eq!(dates.len(), 13);
    assert_eq!(dates[0], "2026-01-09T00:00:00+00:00");
    assert_eq!(dates[12], "2026-12-11T00:00:00+00:00");
}

#[tokio::test]
async fn test_unknown_zone_returns_404() {
    let response = get(state_from_fixture(), "/rosenheim?zone=7").await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        body_to_json(response).await,
        serde_json::json!({"detail": "Zone not found"})
    );
}

#[tokio::test]
async fn test_missing_or_blank_zone_returns_400() {
    for path in ["/rosenheim", "/rosenheim?zone=%20"] {
        let response = get(state_from_fixture(), path).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
    }
}

#[tokio::test]
async fn test_the_zone_list_is_the_documented_one() {
    let response = get(state_from_fixture(), "/rosenheim/zones").await;
    assert_eq!(response.status(), StatusCode::OK);
    let listed = json_strings(response).await;

    assert_eq!(listed, ["1", "2", "3", "4", "5", "6"]);
    assert_eq!(
        listed,
        documented_enum(state_from_fixture(), "/rosenheim", "zone").await
    );
}
