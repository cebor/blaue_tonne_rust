use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use blaue_tonne_rust::cache::PdfCache;
use blaue_tonne_rust::config::{
    ConfigError, Settings, bind_addr_from_env, healthcheck_url, load_plans,
};
use blaue_tonne_rust::errors::PlanError;
use blaue_tonne_rust::{AppState, build_router};
use ipnet::IpNet;
use tokio::net::TcpListener;
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

/// Shorter than the Dockerfile's `HEALTHCHECK --timeout`, so a probe that hangs
/// ends as this process's exit code rather than as a kill.
const HEALTHCHECK_TIMEOUT: Duration = Duration::from_secs(3);

/// A fault that ends the process with exit code 1.
#[derive(Debug, thiserror::Error)]
enum Fatal {
    #[error("failed to load the plans config {}: {source}", .path.display())]
    LoadPlans { path: PathBuf, source: ConfigError },
    #[error("failed to build an index: {0}")]
    BuildIndex(#[from] PlanError),
    #[error("failed to bind {addr}: {source}")]
    Bind {
        addr: String,
        source: std::io::Error,
    },
    #[error("server error: {0}")]
    Serve(#[source] std::io::Error),
}

#[tokio::main]
async fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        return healthcheck().await;
    }
    init_tracing();
    match run(Settings::from_env()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(fault) => {
            error!(error = %fault, "exiting");
            ExitCode::FAILURE
        }
    }
}

/// `blaue_tonne_rust healthcheck`: GET /health, exit 0 (healthy) or 1. Used by
/// the Docker HEALTHCHECK, because the distroless image has no shell or curl.
async fn healthcheck() -> ExitCode {
    let url = healthcheck_url(&bind_addr_from_env());
    let healthy = match reqwest::Client::builder()
        .timeout(HEALTHCHECK_TIMEOUT)
        .build()
    {
        Ok(client) => client
            .get(&url)
            .send()
            .await
            .is_ok_and(|r| r.status().is_success()),
        Err(_) => false,
    };
    if healthy {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// `RUST_LOG` takes full control when set; `blaue_tonne_rust=info` applies only
/// when it is absent.
fn init_tracing() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("blaue_tonne_rust=info")),
        )
        .init();
}

/// Read every plan, then serve until SIGINT/SIGTERM.
async fn run(settings: Settings) -> Result<(), Fatal> {
    log_trusted_proxies(&settings.forwarded_allow_ips);

    let plans = load_plans(&settings.plans_path).map_err(|source| Fatal::LoadPlans {
        path: settings.plans_path.clone(),
        source,
    })?;
    info!(
        landkreis = plans.landkreis.len(),
        stadt = plans.stadt.len(),
        "loaded the plans config"
    );

    let cache = PdfCache::open(settings.cache_dir, settings.cache_ttl);
    let state = AppState::build(&plans, &cache).await?;
    info!(
        districts = state.landkreis.len(),
        zones = state.stadt.len(),
        "built the indexes"
    );

    let listener = TcpListener::bind(&settings.bind_addr)
        .await
        .map_err(|source| Fatal::Bind {
            addr: settings.bind_addr.clone(),
            source,
        })?;
    info!(addr = %settings.bind_addr, "listening, API docs under /docs");

    let app = build_router(state, settings.forwarded_allow_ips);
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .map_err(Fatal::Serve)
}

/// The allowlist as parsed: `*` shows as the two default routes it expands to.
fn log_trusted_proxies(allow_ips: &[IpNet]) {
    if allow_ips.is_empty() {
        info!("FORWARDED_ALLOW_IPS is empty, X-Forwarded-For is not trusted");
    } else {
        let networks = allow_ips
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        info!(%networks, "X-Forwarded-For is trusted from these peers");
    }
}

/// Resolves on SIGINT (ctrl+c) or SIGTERM (`docker stop` / Kubernetes), letting
/// `axum::serve` shut down gracefully.
///
/// The handlers are installed explicitly because PID 1 — which this process is
/// in the container — ignores signals it has no handler for.
async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    info!("shutdown signal received, stopping");
}
