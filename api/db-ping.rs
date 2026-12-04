//! `api/db-ping.rs` — Phase 1 spike function (NOT part of /api/v1).
//!
//! Deploys once with `DATABASE_URL` set (e.g. your Neon connection string) so we
//! can measure, from inside the Vercel Rust runtime: cold connect + one query
//! round-trip latency to Postgres/SQLite. Returns a diagnostic JSON envelope;
//! it never uses production error semantics.

use serde_json::{json, Value};
use vercel_runtime::{Error, Request, run, service_fn};

#[tokio::main]
async fn main() -> Result<(), Error> {
    let service = service_fn(handler);
    run(service).await
}

async fn handler(_req: Request) -> Result<Value, Error> {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        return Ok(json!({ "ok": false, "error": "DATABASE_URL not set" }));
    };

    if url.starts_with("sqlite:") {
        // SQLite probes land in Phase 3 (see crates/db features).
        return Ok(json!({ "ok": false, "error": "sqlite probe not implemented yet" }));
    }

    match pipeline_db::ping_postgres(&url).await {
        Ok(probe) => Ok(json!({
            "ok": true,
            "backend": probe.backend,
            "select_one": probe.select_one,
            "latency_ms": probe.latency_ms
        })),
        Err(e) => Ok(json!({ "ok": false, "error": e.to_string() })),
    }
}
