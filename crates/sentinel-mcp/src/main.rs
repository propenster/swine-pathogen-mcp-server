//! Entry point. Speaks MCP over stdio (for Claude Desktop, Cursor and friends)
//! or over streamable HTTP (for the web app).

use anyhow::Result;
use rmcp::{transport::stdio, ServiceExt};
use sentinel_mcp::SentinelServer;
use sentinel_tools::job::JobQueue;
use std::sync::Arc;

#[tokio::main]
async fn main() -> Result<()> {
    // stdout is the MCP transport in stdio mode; logs must go to stderr or they
    // corrupt the protocol stream.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "sentinel=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();

    let mode = std::env::args().nth(1).unwrap_or_else(|| "stdio".into());
    ensure_bio_tools_on_path();
    let heavy = std::env::var("SENTINEL_MAX_HEAVY_JOBS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1usize);
    let corpus_version =
        std::env::var("SENTINEL_CORPUS_VERSION").unwrap_or_else(|_| "unversioned".into());

    let jobs = Arc::new(JobQueue::new(heavy));
    let server = SentinelServer::new(jobs, corpus_version).with_corpus_from_env();

    match mode.as_str() {
        "stdio" => {
            tracing::info!("sentinel-mcp on stdio");
            let service = server.serve(stdio()).await?;
            service.waiting().await?;
        }
        "http" => {
            let addr = std::env::var("SENTINEL_MCP_ADDR")
                // Bind loopback by default. The MCP endpoint is an internal
                // interface; exposing it on 0.0.0.0 publishes an unauthenticated
                // tool surface to anything that can route to the host.
                .unwrap_or_else(|_| "127.0.0.1:8000".into());
            tracing::info!(%addr, "sentinel-mcp on streamable http");
            serve_http(server, &addr).await?;
        }
        other => anyhow::bail!("unknown mode {other:?}; expected `stdio` or `http`"),
    }
    Ok(())
}

#[cfg(feature = "http")]
async fn serve_http(server: SentinelServer, addr: &str) -> Result<()> {
    use rmcp::transport::streamable_http_server::{
        session::local::LocalSessionManager, StreamableHttpService,
    };
    let service = StreamableHttpService::new(
        move || Ok(server.clone()),
        LocalSessionManager::default().into(),
        Default::default(),
    );
    let app = axum::Router::new().nest_service("/mcp", service);
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(not(feature = "http"))]
async fn serve_http(_server: SentinelServer, _addr: &str) -> Result<()> {
    anyhow::bail!("rebuild with `--features http` for the streamable HTTP transport")
}

/// If `mafft` is not on `PATH` (e.g. `sentinel-api` launched from a shell
/// without `mamba activate bio`), append common local conda/mamba bin dirs.
fn ensure_bio_tools_on_path() {
    let path = std::env::var("PATH").unwrap_or_default();
    let has_mafft = std::env::split_paths(&path).any(|d| d.join("mafft").is_file());
    if has_mafft {
        return;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let mut dirs: Vec<std::path::PathBuf> = std::env::split_paths(&path).collect();
    for env_name in ["bio", "sentinel"] {
        let bin = std::path::PathBuf::from(&home)
            .join("miniforge3/envs")
            .join(env_name)
            .join("bin");
        if bin.is_dir() {
            dirs.push(bin);
        }
    }
    if let Ok(joined) = std::env::join_paths(dirs) {
        std::env::set_var("PATH", joined);
    }
}
