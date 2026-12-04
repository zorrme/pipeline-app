//! `src/server.rs` — local development server (bin: `dev-server`).
//!
//! Mirrors the shape of the future API handlers so `cargo run --bin dev-server`
//! gives a stable `/api/v1/*` surface for Vite's proxy and manual curl checks
//! before the Vercel functions are wired up.

use axum::{routing::get, Json, Router};
use serde_json::{json, Value};
use std::net::SocketAddr;
use tokio::net::TcpListener;

async fn healthz() -> Json<Value> {
    Json(json!({
        "status": "ok",
        "service": "pipeline-api-dev-server",
        "version": env!("CARGO_PKG_VERSION")
    }))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(3000);

    let app = Router::new().route("/api/v1/healthz", get(healthz));
    let addr: SocketAddr = format!("0.0.0.0:{port}").parse()?;

    println!("dev-server listening on http://localhost:{port}/api/v1/healthz");
    axum::serve(TcpListener::bind(addr).await?, app).await?;
    Ok(())
}
