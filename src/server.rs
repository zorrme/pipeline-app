//! `src/server.rs` — local development server (bin: `dev-server`).
//!
//! Mounts the *same* router and boot path the Vercel functions use ([`pipeline_api::app`
//! / [`pipeline_api::init_state`] via lib), so there is no dev/prod drift: what curl
//! sees on :3000 is exactly what the contract tests pin and what production ships.
//!
//! Run with `cargo run --bin dev-server`; `$PORT` overrides the default 3000 (the Vite
//! proxy targets it — §9 Phase 4). `$DATABASE_URL` and `$PIPELINE_API_KEY` are read by
//! [`pipeline_api::init_state`] exactly as in deployment.

use std::net::SocketAddr;
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(3000);

    // Migrations + optional API-key gate happen once, at boot — same as every function.
    let state = pipeline_api::init_state().await;
    let app = pipeline_api::app(state);

    let addr: SocketAddr = format!("0.0.0.0:{port}").parse()?;
    println!("dev-server listening on http://localhost:{port}/api/v1/healthz");

    // axum::serve handles graceful Ctrl-C shutdown itself; no extra signal wiring needed.
    axum::serve(TcpListener::bind(addr).await?, app).await?;
    Ok(())
}
