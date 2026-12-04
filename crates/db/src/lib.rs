//! `pipeline-db` — data-layer foundation.
//!
//! Phase 3 adds migrations, repositories (deals CRUD + soft delete), the pipeline
//! aggregation query, the `deal_events` writer, and the idempotency-key store.
//! This phase ships only the connection probe used by `api/db-ping`.

use sqlx::{postgres::PgConnectOptions, postgres::PgPoolOptions};
use std::time::Instant;

/// Outcome of a live connection probe against `url`.
pub struct Probe {
    pub backend: &'static str,
    pub select_one: i64,
    pub latency_ms: u128,
}

/// Connects to Postgres, runs `SELECT 1`, and reports latency end-to-end.
/// Single connection — mirrors what a cold serverless invocation pays.
pub async fn ping_postgres(url: &str) -> Result<Probe, sqlx::Error> {
    let started = Instant::now();

    let options: PgConnectOptions = url.parse()?;
    let pool = PgPoolOptions::new().max_connections(1).connect_lazy_with(options);

    let select_one: i64 = sqlx::query_scalar::<_, i64>("SELECT 1 AS n")
        .fetch_one(&pool)
        .await?;

    Ok(Probe {
        backend: "postgres",
        select_one,
        latency_ms: started.elapsed().as_millis(),
    })
}
