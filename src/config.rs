use ipnet::IpNet;
use serde::Deserialize;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The plan PDF URLs of `plans.yaml`, one list per area. Both keys are
/// required; `deny_unknown_fields` rejects anything else, including the
/// former single `plans:` list.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plans {
    pub landkreis: Vec<String>,
    pub stadt: Vec<String>,
}

/// Why `plans.yaml` could not be loaded.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read the file: {0}")]
    Read(#[from] std::io::Error),
    #[error("invalid YAML: {0}")]
    Yaml(#[from] serde_yaml_ng::Error),
    #[error("invalid plan URL {url:?}: {source}")]
    UnparseableUrl {
        url: String,
        source: url::ParseError,
    },
    #[error("plan URL {url:?} must use http or https, got {scheme:?}")]
    UnsupportedScheme { url: String, scheme: String },
    #[error("plan URL {url:?} must point at a .pdf path")]
    NotAPdf { url: String },
}

/// Reject a plan URL that `download_pdf` could never fetch: scheme must be
/// `http`/`https`, and the URL *path* must end in `.pdf`.
///
/// Matching on the path rather than the whole string lets a link carry a query
/// string or fragment (`…/Abfuhrplan_2027.pdf?v=2`). This is the only place the
/// rule lives; `download.rs` does not repeat it.
fn validate_plan_url(url: &str) -> Result<(), ConfigError> {
    let parsed = url::Url::parse(url).map_err(|source| ConfigError::UnparseableUrl {
        url: url.to_string(),
        source,
    })?;

    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(ConfigError::UnsupportedScheme {
            url: url.to_string(),
            scheme: parsed.scheme().to_string(),
        });
    }

    if !parsed.path().to_lowercase().ends_with(".pdf") {
        return Err(ConfigError::NotAPdf {
            url: url.to_string(),
        });
    }

    Ok(())
}

/// Read `plans.yaml` into the plan PDF URLs per area, every one of them validated.
pub fn load_plans(path: &Path) -> Result<Plans, ConfigError> {
    let content = fs::read_to_string(path)?;
    let plans: Plans = serde_yaml_ng::from_str(&content)?;
    for url in plans.landkreis.iter().chain(&plans.stadt) {
        validate_plan_url(url)?;
    }
    Ok(plans)
}

/// The two default routes, which together cover every address. `*` expands to
/// these, so trusting every peer stays a value in the allowlist rather than a
/// special case `resolve_client_ip` has to know about.
const TRUST_EVERY_PEER: [IpNet; 2] = [
    IpNet::new_assert(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
    IpNet::new_assert(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0),
];

/// Parse the `FORWARDED_ALLOW_IPS` value into a list of trusted networks.
///
/// Accepts both plain IPs (`"127.0.0.1"`) and CIDR notation (`"10.0.0.0/8"`),
/// comma-separated. Whitespace is trimmed and empty entries are ignored.
/// Invalid entries are logged via `tracing::warn!` and skipped.
///
/// A `*` entry trusts every peer and makes the rest of the list redundant, so it
/// short-circuits to [`TRUST_EVERY_PEER`]. Startup logs the two networks rather
/// than the `*` that produced them.
pub fn parse_forwarded_allow_ips(raw: &str) -> Vec<IpNet> {
    if raw.split(',').any(|entry| entry.trim() == "*") {
        return TRUST_EVERY_PEER.to_vec();
    }

    raw.split(',')
        .filter_map(|s| {
            let s = s.trim();
            if s.is_empty() {
                return None;
            }
            s.parse::<IpNet>()
                .or_else(|_| s.parse::<std::net::IpAddr>().map(IpNet::from))
                .map_err(|e| {
                    tracing::warn!(entry = s, error = %e, "ignoring an invalid FORWARDED_ALLOW_IPS entry")
                })
                .ok()
        })
        .collect()
}

/// The URL the `healthcheck` subcommand probes, derived from `BIND_ADDR`.
///
/// An unspecified bind address (`0.0.0.0`, `[::]`) is not an address to connect
/// to, so it becomes the matching loopback; `SocketAddr`'s `Display` brackets
/// IPv6. Anything that is not a socket address — a hostname — is used as given.
pub fn healthcheck_url(bind_addr: &str) -> String {
    let host = match bind_addr.parse::<SocketAddr>() {
        Ok(addr) if addr.ip().is_unspecified() => {
            let loopback: IpAddr = match addr.ip() {
                IpAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
                IpAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
            };
            SocketAddr::new(loopback, addr.port()).to_string()
        }
        _ => bind_addr.to_string(),
    };

    format!("http://{host}/health")
}

const SECS_PER_MINUTE: u64 = 60;
const SECS_PER_HOUR: u64 = 60 * SECS_PER_MINUTE;
const SECS_PER_DAY: u64 = 24 * SECS_PER_HOUR;

/// How long a cached plan PDF counts as fresh when `PDF_CACHE_TTL` is unset.
pub const DEFAULT_CACHE_TTL: Duration = Duration::from_secs(30 * SECS_PER_DAY);

/// Directory name appended to whichever cache root is in effect.
const CACHE_SUBDIR: &str = "blaue_tonne_rust";

/// Seconds per unit of a `PDF_CACHE_TTL` suffix; `None` for anything else.
fn unit_secs(suffix: char) -> Option<u64> {
    match suffix {
        's' => Some(1),
        'm' => Some(SECS_PER_MINUTE),
        'h' => Some(SECS_PER_HOUR),
        'd' => Some(SECS_PER_DAY),
        _ => None,
    }
}

/// Parse `PDF_CACHE_TTL` — `30d`, `12h`, `90m`, `45s`, or a bare number of
/// seconds. Bad input warns and falls back to [`DEFAULT_CACHE_TTL`].
///
/// `0` is legal and means "never fresh": every plan is re-downloaded, but the
/// cache is still written, so the stale fallback in `build_index` keeps working.
pub fn parse_cache_ttl(raw: &str) -> Duration {
    let raw = raw.trim();
    if raw.is_empty() {
        return DEFAULT_CACHE_TTL;
    }

    let (digits, multiplier) = match raw.chars().last().and_then(unit_secs) {
        // Every suffix is ASCII: dropping one byte drops the whole char.
        Some(multiplier) => (&raw[..raw.len() - 1], multiplier),
        None => (raw, 1),
    };

    match digits.parse::<u64>() {
        Ok(n) => match n.checked_mul(multiplier) {
            Some(secs) => Duration::from_secs(secs),
            None => {
                tracing::warn!(value = raw, "PDF_CACHE_TTL overflows, using the default");
                DEFAULT_CACHE_TTL
            }
        },
        Err(e) => {
            tracing::warn!(value = raw, error = %e, "ignoring an invalid PDF_CACHE_TTL, using the default");
            DEFAULT_CACHE_TTL
        }
    }
}

/// Resolve the PDF cache directory from the three environment values that can
/// determine it. `None` means the cache is switched off.
///
/// `PDF_CACHE_DIR` **unset** picks the default location; **set to an empty
/// value** turns the cache off.
///
/// A pure function of its three inputs so it is testable without mutating
/// process-wide environment variables.
pub fn cache_dir_from(
    cache_dir: Option<&str>,
    xdg_cache_home: Option<&str>,
    home: Option<&str>,
) -> Option<PathBuf> {
    if let Some(explicit) = cache_dir {
        let explicit = explicit.trim();
        return (!explicit.is_empty()).then(|| PathBuf::from(explicit));
    }

    let root = xdg_cache_home
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            home.map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|h| PathBuf::from(h).join(".cache"))
        })
        // Last resort: always writable, but may be wiped between starts.
        .unwrap_or_else(std::env::temp_dir);

    Some(root.join(CACHE_SUBDIR))
}

const DEFAULT_BIND_ADDR: &str = "0.0.0.0:8080";
const DEFAULT_PLANS_PATH: &str = "plans.yaml";

/// Everything the service reads from its environment, read once at startup.
pub struct Settings {
    pub bind_addr: String,
    pub plans_path: PathBuf,
    /// Peers whose `X-Forwarded-For` is trusted; see [`parse_forwarded_allow_ips`].
    pub forwarded_allow_ips: Vec<IpNet>,
    /// `None`: the cache is switched off; see [`cache_dir_from`].
    pub cache_dir: Option<PathBuf>,
    pub cache_ttl: Duration,
}

impl Settings {
    pub fn from_env() -> Self {
        let var = |name: &str| std::env::var(name).ok();
        Self {
            bind_addr: bind_addr_from_env(),
            plans_path: PathBuf::from(
                var("PLANS_PATH").unwrap_or_else(|| DEFAULT_PLANS_PATH.to_string()),
            ),
            forwarded_allow_ips: parse_forwarded_allow_ips(
                &var("FORWARDED_ALLOW_IPS").unwrap_or_default(),
            ),
            cache_dir: cache_dir_from(
                var("PDF_CACHE_DIR").as_deref(),
                var("XDG_CACHE_HOME").as_deref(),
                var("HOME").as_deref(),
            ),
            cache_ttl: parse_cache_ttl(&var("PDF_CACHE_TTL").unwrap_or_default()),
        }
    }
}

/// `BIND_ADDR`, or the default. Separate from [`Settings`] because the
/// `healthcheck` subcommand needs only this and runs before tracing exists.
pub fn bind_addr_from_env() -> String {
    std::env::var("BIND_ADDR").unwrap_or_else(|_| DEFAULT_BIND_ADDR.to_string())
}
