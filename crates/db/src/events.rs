//! `deal_events` writer — the audit trail required by spec §4/§7.
//!
//! Every mutation site records its event *inside* the same transaction as the write
//! it audits, so an event row can never survive a rollback of its mutation (and no
//! mutation can happen un-audited). `api_key_hash` stays NULL while writes are
//! ungated; Phase 4 fills it from the SHA-256 of `PIPELINE_API_KEY`.

use crate::id::new_id;
use crate::time::now_rfc3339;
use crate::Db;

/// Event kinds — must match the CHECK constraint in migration 0001 exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    Created,
    Advanced,
    Returned,
    Updated,
    Deleted,
}

impl EventKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            EventKind::Created => "CREATED",
            EventKind::Advanced => "ADVANCED",
            EventKind::Returned => "RETURNED",
            EventKind::Updated => "UPDATED",
            EventKind::Deleted => "DELETED",
        }
    }
}

/// INSERTs one audit row inside an open transaction. `dialect` is passed in because a
/// [`sqlx::Transaction`] carries no dialect of its own; placeholders come from it so
/// the SQL stays engine-neutral.
pub async fn record<'a, E>(
    conn: E,
    db: &Db,
    deal_id: &str,
    kind: EventKind,
    from_stage: Option<&str>,
    to_stage: Option<&str>,
) -> Result<(), sqlx::Error>
where
    E: sqlx::any::AnyExecutor<'a>,
{
    let p = |n: usize| db.dialect().ph(n);

    // sqlx 0.8 has no Executor impl on Transaction; AsMut hands out the underlying
    // connection, which *is* an executor for the `any` pool.

    sqlx::query(&format!(
        "INSERT INTO deal_events (id, deal_id, event, from_stage, to_stage, api_key_hash, at) VALUES ({},{},{},{},{},{},{})",
        p(1), p(2), p(3), p(4), p(5), p(6), p(7)
    ))
    .bind(new_id())
    .bind(deal_id)
    .bind(kind.as_str())
    .bind(from_stage)
    .bind(to_stage)
    // NULL while writes are ungated; SHA-256 of PIPELINE_API_KEY in locked mode
    // (spec §7 — set once at startup via `Db::set_api_key_hash`).
    .bind(db.api_key_hash())
    .bind(now_rfc3339())
    .execute(conn)
    .await?;

    Ok(())
}
