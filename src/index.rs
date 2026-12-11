//! The district index: every plan read once at startup, then served from memory.
//!
//! Nothing expires and nothing is fetched per request. A new `plans.yaml` — or a
//! corrected PDF under an unchanged URL — is picked up on restart only.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::time::Duration;

use bytes::Bytes;
use chrono::NaiveDate;
use reqwest::Client;

use crate::cache::PdfCache;
use crate::download::download_pdf;
use crate::errors::PlanError;
use crate::pdf_parser::{Area, District, DistrictKey};

/// Whole-exchange timeout for fetching one plan PDF at startup.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30);

/// All known districts and their collection dates. Immutable once built.
#[derive(Debug, Default)]
pub struct DistrictIndex {
    districts: HashMap<DistrictKey, District>,
}

impl DistrictIndex {
    pub fn lookup(&self, key: &DistrictKey) -> Option<&[NaiveDate]> {
        self.districts.get(key).map(|d| d.dates.as_slice())
    }

    /// Every district's printed name, sorted — the list `/docs` and
    /// `GET /lk_rosenheim/districts` offer.
    ///
    /// Sorted by code point, so umlaut initials land after `Z`. Deterministic is
    /// what a dropdown needs; collation is not worth a dependency.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.districts.values().map(|d| d.name.clone()).collect();
        names.sort();
        names
    }

    pub fn len(&self) -> usize {
        self.districts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.districts.is_empty()
    }

    /// Build an index from ready-made entries, for tests that want a known set
    /// of districts without a PDF. The name as given stays the printed one.
    ///
    /// An entry whose name is empty after normalization is dropped: no lookup
    /// could reach it.
    pub fn from_pairs(entries: impl IntoIterator<Item = (String, Vec<NaiveDate>)>) -> Self {
        Self {
            districts: entries
                .into_iter()
                .filter_map(|(name, dates)| {
                    Some((DistrictKey::new(&name)?, District { name, dates }))
                })
                .collect(),
        }
    }

    /// Merge one plan into the index. A district already present keeps its first
    /// printed name and gets the new dates appended in plan order — not
    /// deduplicated, not sorted.
    fn add_plan(&mut self, districts: HashMap<DistrictKey, District>) {
        for (key, district) in districts {
            match self.districts.entry(key) {
                Entry::Occupied(mut known) => known.get_mut().dates.extend(district.dates),
                Entry::Vacant(slot) => {
                    slot.insert(district);
                }
            }
        }
    }
}

/// Where a plan's districts came from. Its `as_str` is the `source` field of
/// the "indexed plan" log line, which operators filter on.
#[derive(Clone, Copy)]
enum PlanSource {
    Url,
    Cache,
    StaleCache,
}

impl PlanSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Url => "url",
            Self::Cache => "cache",
            Self::StaleCache => "stale-cache",
        }
    }
}

/// One plan's districts and where they were read from.
struct LoadedPlan {
    districts: HashMap<DistrictKey, District>,
    source: PlanSource,
    /// Zero for [`PlanSource::Url`], the cached file's age otherwise.
    age: Duration,
}

/// Download and parse every configured plan into one index.
///
/// Fails on the first plan that cannot be read, except for a plan whose PDF is
/// gone upstream (HTTP 404): that one is skipped with a WARN. Indexing no plan
/// at all is fatal.
///
/// `cache` is consulted before every download, and is used as a fallback when a
/// download fails.
pub async fn build_index(
    area: Area,
    plan_urls: &[String],
    cache: &PdfCache,
) -> Result<DistrictIndex, PlanError> {
    // Local to the build: after this returns, the service does no network I/O.
    let client = Client::builder()
        .timeout(DOWNLOAD_TIMEOUT)
        .build()
        .map_err(|e| PlanError::failed(format!("failed to build HTTP client: {e}")))?;

    let mut index = DistrictIndex::default();
    let mut plans_indexed = 0usize;

    for url in plan_urls {
        let Some(plan) = load_plan(area, &client, cache, url).await? else {
            continue;
        };
        tracing::info!(
            area = area.as_str(),
            %url,
            source = plan.source.as_str(),
            age_secs = plan.age.as_secs(),
            districts = plan.districts.len(),
            "indexed plan"
        );
        index.add_plan(plan.districts);
        plans_indexed += 1;
    }

    // Every plan retired, or none configured. An empty index would answer
    // "District not found" for every name in the county.
    if plans_indexed == 0 {
        return Err(PlanError::failed(format!(
            "none of the {} configured {} plan(s) could be read",
            plan_urls.len(),
            area.as_str()
        )));
    }

    // Read, but nothing in them: the table's layout changed, or the URL serves a
    // different document now. Same consequence, hence its own message.
    if index.is_empty() {
        return Err(PlanError::failed(format!(
            "the {plans_indexed} {} plan(s) read carried no districts",
            area.as_str()
        )));
    }

    Ok(index)
}

/// Fresh cache entry, else the source, else an expired cache entry.
/// `Ok(None)`: retired upstream (404).
async fn load_plan(
    area: Area,
    client: &Client,
    cache: &PdfCache,
    url: &str,
) -> Result<Option<LoadedPlan>, PlanError> {
    if let Some(plan) = fresh_cached_plan(area, cache, url).await {
        return Ok(Some(plan));
    }

    match download_pdf(client, url).await {
        Ok(bytes) => {
            // Parse before write, so bytes that will not parse never reach the
            // cache.
            let districts = parse_plan(area, url, bytes.clone()).await?;
            cache.put(url, &bytes);
            Ok(Some(LoadedPlan {
                districts,
                source: PlanSource::Url,
                age: Duration::ZERO,
            }))
        }

        // 404 means retired, so the cache is not consulted: a copy would keep a
        // withdrawn plan alive for as long as the file survives.
        Err(PlanError::Retired(_)) => {
            tracing::warn!(
                %url,
                "plan is gone upstream, skipping it — prune it from plans.yaml"
            );
            Ok(None)
        }

        Err(download_error) => stale_cached_plan(area, cache, url, download_error)
            .await
            .map(Some),
    }
}

/// A cached copy within its TTL. One that will not parse means the entry is bad
/// rather than the plan: WARN, and `None` so the caller refetches.
async fn fresh_cached_plan(area: Area, cache: &PdfCache, url: &str) -> Option<LoadedPlan> {
    let cached = cache.get(url).filter(|c| c.fresh)?;
    match parse_plan(area, url, cached.bytes).await {
        Ok(districts) => Some(LoadedPlan {
            districts,
            source: PlanSource::Cache,
            age: cached.age,
        }),
        Err(e) => {
            tracing::warn!(%url, error = %e, "cached copy is unusable, refetching");
            None
        }
    }
}

/// The source is unreachable: fall back to an expired copy, with a WARN as the
/// only signal that this happened. Without a usable copy, `download_error` is
/// returned — the failed fetch is the cause, not the parse.
async fn stale_cached_plan(
    area: Area,
    cache: &PdfCache,
    url: &str,
    download_error: PlanError,
) -> Result<LoadedPlan, PlanError> {
    let Some(stale) = cache.get(url) else {
        return Err(download_error);
    };

    match parse_plan(area, url, stale.bytes).await {
        Ok(districts) => {
            tracing::warn!(
                %url,
                error = %download_error,
                age_secs = stale.age.as_secs(),
                "plan could not be fetched, serving a stale cached copy"
            );
            Ok(LoadedPlan {
                districts,
                source: PlanSource::StaleCache,
                age: stale.age,
            })
        }
        Err(parse_error) => {
            tracing::warn!(
                %url,
                error = %parse_error,
                "stale cached copy is unusable too"
            );
            Err(download_error)
        }
    }
}

/// Parse one plan's bytes on a blocking thread. A failure names `url`.
///
/// `spawn_blocking` for the panic, not for the runtime: `pdf_oxide` is fed
/// third-party bytes and a panic in it arrives here as a `JoinError`, becoming a
/// `PlanError` instead of a backtrace on stderr and exit 101.
async fn parse_plan(
    area: Area,
    url: &str,
    pdf_bytes: Bytes,
) -> Result<HashMap<DistrictKey, District>, PlanError> {
    tokio::task::spawn_blocking(move || area.index_plan(&pdf_bytes))
        .await
        .unwrap_or_else(|e| Err(PlanError::failed(format!("PDF parse task failed: {e}"))))
        .map_err(|e| PlanError::failed(format!("{url}: {e}")))
}
