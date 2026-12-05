//! Idempotency-key store (spec §5) — retry-safe writes while auth-free.
//!
//! A `Idempotency-Key` header is claimed atomically via the PRIMARY KEY +
//! `ON CONFLICT DO NOTHING`: exactly one caller wins the insert, losers find the
//! in-flight row (empty `response_json` sentinel) or the completed JSON and replay it.
//! The lazy sweep drops expired claims so a retry 24 h later starts fresh. Phase 4
//! hardens the first-write race with a per-key advisory lock on Postgres.

use crate::time::{now_rfc3339, rfc3339_offset_ms};
use crate::Db;

/// Replay window for claimed keys (spec §5): 24 hours.
const TTL_MS: i64 = 86_400_000;

/// What `claim` decided for one key value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claim {
    /// First use of this key — run the handler, then `complete()` with the JSON body.
    Fresh,
    /// A previous call already finished; replay this exact response body.
    Replay(String),
}

/// Claims (or replays) an idempotency key. Returns [`Claim::Replay`] with the stored
/// body when a completed claim exists, otherwise [`Claim::Fresh`].
pub async fn claim(db: &Db, key: &str, request_hash: &str) -> Result<Claim, sqlx::Error> {
    let p = db.dialect();

    // Lazy sweep: ISO-8601 UTC strings sort lexicographically, so a TEXT comparison is
    // a correct expiry test on both engines. Only this key's row is touched.
    sqlx::query(&format!(
        "DELETE FROM api_idempotency_keys WHERE key = {} AND expires_at < {}",
        p.ph(1),
        p.ph(2)
    ))
    .bind(key)
    .bind(now_rfc3339())
    .execute(db.pool())
    .await?;

    let expiry = rfc3339_offset_ms(TTL_MS);
    sqlx::query(&format!(
        "INSERT INTO api_idempotency_keys (key, request_hash, response_json, expires_at) VALUES ({},{},'',{}) ON CONFLICT (key) DO NOTHING",
        p.ph(1),
        p.ph(2),
        p.ph(3)
    ))
    .bind(key)
    .bind(request_hash)
    .bind(expiry)
    .execute(db.pool())
    .await?;

    let stored: Option<String> = sqlx::query_scalar(&format!(
        "SELECT response_json FROM api_idempotency_keys WHERE key = {}",
        p.ph(1)
    ))
    .bind(key)
    .fetch_optional(db.pool())
    .await?;

    Ok(match stored.filter(|body| !body.is_empty()) {
        Some(body) => Claim::Replay(body),
        None => Claim::Fresh,
    })
}

/// Stores the handler's JSON body, turning an in-flight claim into a replayable one.
pub async fn complete(db: &Db, key: &str, response_json: &str) -> Result<(), sqlx::Error> {
    let p = db.dialect();
    sqlx::query(&format!(
        "UPDATE api_idempotency_keys SET response_json = {} WHERE key = {}",
        p.ph(1),
        p.ph(2)
    ))
    .bind(response_json)
    .bind(key)
    .execute(db.pool())
    .await?;

    Ok(())
}
