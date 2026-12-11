use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
    response::Redirect,
};
use chrono::{NaiveDate, NaiveTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use crate::errors::{AppError, ErrorDetail};
use crate::pdf_parser::DistrictKey;
use crate::state::AppState;

/// Successful response from the health endpoint
#[derive(Serialize, utoipa::ToSchema)]
pub struct HealthResponse {
    pub status: String,
}

/// Route of the collection-dates endpoint.
pub(crate) const DATES_PATH: &str = "/lk_rosenheim";

/// Route of the district-list endpoint.
pub(crate) const DISTRICTS_PATH: &str = "/lk_rosenheim/districts";

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DistrictQuery {
    /// Name of the district (Gemeinde), e.g. "Bad Aibling"
    pub district: String,
}

#[utoipa::path(
    get,
    path = "/health",
    responses(
        (status = 200, description = "Service is healthy", body = HealthResponse)
    ),
    tag = "health"
)]
pub async fn health_check() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "healthy".to_string(),
    })
}

/// Sends the service root to the Swagger UI, the only human-facing page here.
pub async fn redirect_to_docs() -> Redirect {
    Redirect::temporary("/docs")
}

fn dates_to_iso(dates: &[NaiveDate]) -> Vec<String> {
    dates
        .iter()
        .map(|d| {
            let dt = d.and_time(NaiveTime::MIN);
            Utc.from_utc_datetime(&dt).to_rfc3339()
        })
        .collect()
}

#[utoipa::path(
    get,
    path = DATES_PATH,
    params(DistrictQuery),
    // Served to clients at /docs: outcome only, never the data source behind it.
    responses(
        (status = 200, description = "Collection dates in RFC 3339 UTC format", body = Vec<String>),
        (status = 400, description = "Missing or invalid `district` query parameter", body = ErrorDetail),
        (status = 404, description = "District not found", body = ErrorDetail),
    ),
    tag = "dates"
)]
pub async fn lk_rosenheim_handler(
    State(state): State<AppState>,
    // A `Result` rather than a bare `Query`, so the rejection becomes an
    // `AppError`: axum's own rejection is a plain-text body, which would not
    // match the documented `ErrorDetail` shape.
    params: Result<Query<DistrictQuery>, QueryRejection>,
) -> Result<Json<Vec<String>>, AppError> {
    let Query(params) = params.map_err(|e| AppError::BadRequest(e.body_text()))?;

    // Empty and whitespace-only names have no key; without this they would answer 404.
    let key = DistrictKey::new(&params.district).ok_or_else(|| {
        AppError::BadRequest("district must not be empty or whitespace-only".to_string())
    })?;
    let dates = state.index.lookup(&key).ok_or(AppError::DistrictNotFound)?;

    Ok(Json(dates_to_iso(dates)))
}

#[utoipa::path(
    get,
    path = DISTRICTS_PATH,
    responses(
        (status = 200, description = "Every district the dates endpoint answers for, sorted", body = Vec<String>),
    ),
    tag = "dates"
)]
pub async fn districts_handler(State(state): State<AppState>) -> Json<Vec<String>> {
    Json(state.index.names())
}
