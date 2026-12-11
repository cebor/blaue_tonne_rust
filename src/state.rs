use std::sync::Arc;

use crate::cache::PdfCache;
use crate::config::Plans;
use crate::errors::PlanError;
use crate::index::{DistrictIndex, build_index};
use crate::pdf_parser::Area;

/// The router's state: one index per area, and nothing else.
#[derive(Clone)]
pub struct AppState {
    /// Landkreis districts, keyed by district name.
    pub landkreis: Arc<DistrictIndex>,
    /// Stadt Rosenheim zones, keyed by zone number.
    pub stadt: Arc<DistrictIndex>,
}

impl AppState {
    /// Read every configured plan and build both indexes. Fatal at startup when
    /// either fails or comes out empty; see [`build_index`].
    pub async fn build(plans: &Plans, cache: &PdfCache) -> Result<Self, PlanError> {
        let landkreis = build_index(Area::Landkreis, &plans.landkreis, cache).await?;
        let stadt = build_index(Area::Stadt, &plans.stadt, cache).await?;
        Ok(Self::from_indexes(landkreis, stadt))
    }

    pub fn from_indexes(landkreis: DistrictIndex, stadt: DistrictIndex) -> Self {
        Self {
            landkreis: Arc::new(landkreis),
            stadt: Arc::new(stadt),
        }
    }
}
