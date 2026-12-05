//! `api/api.rs` — production catch-all function (spec §9 Phase 6).
//!
//! One binary serves every request under `/api/*`, mounting the *same* router and boot
//! path as `dev-server` (`pipeline_api::app` / `init_state`) — no dev/prod drift, and a
//! single cold-start unit on Vercel instead of one per route. Migrations run once at
//! boot (idempotent via sqlx's `_sqlx_migrations` lock table); reads stay open-mode-
//! friendly, writes are gated by `PIPELINE_API_KEY` when set (§7).
//!
//! Route wiring lives in `vercel.json`: `/api/health` and `/api/db-ping` keep their own
//! functions for ops probes; everything else (API + SPA fallback) rewrites here.

use tower::ServiceBuilder;
use vercel_runtime::{Error, axum::VercelLayer};

#[tokio::main]
async fn main() -> Result<(), Error> {
    // Same boot as dev-server: connect + migrate. `$DATABASE_URL` is overridden in
    // production (Neon); the default `sqlite:./dev.db` only ever applies locally.
    let state = pipeline_api::init_state().await;

    let service = ServiceBuilder::new()
        .layer(VercelLayer::new())
        .service(pipeline_api::app(state));

    vercel_runtime::run(service).await
}
