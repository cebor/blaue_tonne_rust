use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
    response::Redirect,
};
use chrono::{NaiveDate, NaiveTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use crate::errors::{AppError, ErrorDetail};
use crate::index::DistrictIndex;
use crate::pdf_parser::DistrictKey;
use crate::state::AppState;

/// Successful response from the health endpoint
#[derive(Serialize, utoipa::ToSchema)]
pub struct HealthResponse {
    pub status: String,
}

/// Route of the Landkreis collection-dates endpoint.
pub(crate) const LK_DATES_PATH: &str = "/lk_rosenheim";

/// Route of the Landkreis district-list endpoint.
pub(crate) const LK_DISTRICTS_PATH: &str = "/lk_rosenheim/districts";

/// Route of the Stadt Rosenheim collection-dates endpoint.
pub(crate) const STADT_DATES_PATH: &str = "/rosenheim";

/// Route of the Stadt Rosenheim zone-list endpoint.
pub(crate) const STADT_ZONES_PATH: &str = "/rosenheim/zones";

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DistrictQuery {
    /// Name of the district (Gemeinde), e.g. "Bad Aibling"
    pub district: String,
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ZoneQuery {
    /// Collection zone of Stadt Rosenheim, e.g. "3"
    pub zone: String,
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

/// The dates `name` maps to in `index`, or `not_found`.
fn lookup_dates(
    index: &DistrictIndex,
    name: &str,
    not_found: AppError,
) -> Result<Json<Vec<String>>, AppError> {
    // Empty and whitespace-only names have no key; without this they would answer 404.
    let key = DistrictKey::new(name).ok_or_else(|| {
        AppError::BadRequest("the value must not be empty or whitespace-only".to_string())
    })?;
    let dates = index.lookup(&key).ok_or(not_found)?;
    Ok(Json(dates_to_iso(dates)))
}

#[utoipa::path(
    get,
    path = LK_DATES_PATH,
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
    lookup_dates(
        &state.landkreis,
        &params.district,
        AppError::DistrictNotFound,
    )
}

#[utoipa::path(
    get,
    path = STADT_DATES_PATH,
    params(ZoneQuery),
    // Served to clients at /docs: outcome only, never the data source behind it.
    responses(
        (status = 200, description = "Collection dates in RFC 3339 UTC format", body = Vec<String>),
        (status = 400, description = "Missing or invalid `zone` query parameter", body = ErrorDetail),
        (status = 404, description = "Zone not found", body = ErrorDetail),
    ),
    tag = "dates"
)]
pub async fn rosenheim_handler(
    State(state): State<AppState>,
    // `Result` for the same reason as on `lk_rosenheim_handler`.
    params: Result<Query<ZoneQuery>, QueryRejection>,
) -> Result<Json<Vec<String>>, AppError> {
    let Query(params) = params.map_err(|e| AppError::BadRequest(e.body_text()))?;
    lookup_dates(&state.stadt, &params.zone, AppError::ZoneNotFound)
}

#[utoipa::path(
    get,
    path = LK_DISTRICTS_PATH,
    responses(
        (status = 200, description = "Every district the dates endpoint answers for, sorted", body = Vec<String>),
    ),
    tag = "dates"
)]
pub async fn districts_handler(State(state): State<AppState>) -> Json<Vec<String>> {
    Json(state.landkreis.names())
}

#[utoipa::path(
    get,
    path = STADT_ZONES_PATH,
    responses(
        (status = 200, description = "Every zone the dates endpoint answers for, sorted", body = Vec<String>),
    ),
    tag = "dates"
)]
pub async fn zones_handler(State(state): State<AppState>) -> Json<Vec<String>> {
    Json(state.stadt.names())
}
