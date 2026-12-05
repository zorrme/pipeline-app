//! Deal repositories + the pipeline aggregate (spec §3 Phase 3, §4/§5 semantics).
//!
//! SQL is assembled per call and every placeholder comes from [`Dialect`], so no
//! function below names an engine. Stage transitions audit themselves through
//! [`events::record`] inside the same transaction as the write: a deal can never
//! exist without its event row, or vice versa.

use crate::events::{EventKind, record};
use crate::id::new_id;
use crate::models::{Deal, StageSummary};
use crate::time::now_rfc3339;
use crate::{Db, Dialect};
use pipeline_core::validation::PAGE_SIZE_MAX;
use pipeline_core::{Cents, Stage};
use sqlx::Row as _;

/// Partial-field patch for `update`; every field is optional and each one COALESCEs
/// into the guarded UPDATE (spec §5 PATCH semantics).
#[derive(Debug, Clone, Default)]
pub struct DealPatch {
    pub company: Option<String>,
    pub contact: Option<String>,
    pub value_cents: Option<Cents>,
}

/// What `update`/`move_stage` decided; Phase 4 maps these onto §5 status codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateOutcome {
    Updated(Deal),
    /// `If-Match` token was stale (or the row changed since the caller last read it).
    Conflict,
    /// No live deal with that id exists.
    NotFound,
}

/// Outcome of a soft delete. Already-deleted is a no-op success (spec §5: idempotent).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteOutcome {
    Deleted,
    AlreadyDeleted,
    NotFound,
}

/// Column order must match [`models::Deal`]`s FromRow impl exactly.
const SELECT_DEAL: &str = "SELECT id, company, contact, value_cents, stage, from_stage, created_at, updated_at FROM deals WHERE deleted_at IS NULL";

/// Inserts a deal seeded at `Lead` and records its CREATED event (spec §4).
pub async fn insert(
    db: &Db,
    company: &str,
    contact: &str,
    value_cents: Cents,
) -> Result<Deal, sqlx::Error> {
    let d = db.dialect();
    let p = |n: usize| d.ph(n);
    let id = new_id();
    let now = now_rfc3339();

    let mut tx = db.pool().begin().await?;
    let deal = {
        // sqlx 0.8 has no `Executor` on Transaction; `AsMut` hands out the connection
        // for this scoped block, and the borrow ends before anything touches `tx` again.
        let conn = tx.as_mut();
        sqlx::query(&format!(
            "INSERT INTO deals (id, company, contact, value_cents, stage, from_stage, created_at, updated_at) VALUES ({},{},{},{},'Lead',NULL,{},{})",
            p(1), p(2), p(3), p(4), p(5), p(6)
        ))
        .bind(&id)
        .bind(company)
        .bind(contact)
        .bind(value_cents as i64) // neither engine encodes u64 directly; CHECK keeps it >= 0
        .bind(&now)
        .bind(&now)
        // Reborrow: `.execute()` consumes the reference, `conn` must survive for `record()`.
        .execute(&mut *conn)
        .await?;
        record(
            conn,
            db,
            &id,
            EventKind::Created,
            None,
            Some(Stage::Lead.display()),
        )
        .await?;
        Deal {
            id: id.clone(),
            company: company.to_owned(),
            contact: contact.to_owned(),
            value_cents,
            stage: Stage::Lead,
            from_stage: None,
            created_at: now.clone(),
            updated_at: now,
        }
    };
    tx.commit().await?;
    Ok(deal)
}

/// Fetches one live deal by id (soft-deleted rows are invisible).
pub async fn get(db: &Db, id: &str) -> Result<Option<Deal>, sqlx::Error> {
    let sql = format!("{SELECT_DEAL} AND id = {}", db.dialect().ph(1));
    sqlx::query_as::<_, Deal>(&sql)
        .bind(id)
        .fetch_optional(db.pool())
        .await
}

/// Live deals, optionally filtered by stage, paged 1-based with a clamped page size
/// (spec §5 pagination). Returns rows plus the unfiltered total.
pub async fn list(
    db: &Db,
    stage: Option<&Stage>,
    page: u32,
    per_page: u32,
) -> Result<(Vec<Deal>, i64), sqlx::Error> {
    let d = db.dialect();
    let per_page = per_page.clamp(1, PAGE_SIZE_MAX);
    let offset = (page.saturating_sub(1) as i64).saturating_mul(per_page as i64);

    // With a filter, stage takes $1 and rows use $2/$3; without one there is no
    // stage bind at all — sqlx maps binds by index even when the SQL has no
    // matching placeholder, and binding None onto LIMIT makes sqlite fail.
    let (extra, limit_ph, offset_ph) = if stage.is_some() {
        (format!(" AND stage = {}", d.ph(1)), d.ph(2), d.ph(3))
    } else {
        (String::new(), d.ph(1), d.ph(2))
    };

    // Counts live in their own query — `SELECT_DEAL` returns columns, not a scalar.
    let count_sql = format!("SELECT COUNT(*) FROM deals WHERE deleted_at IS NULL{extra}");
    let rows_sql = format!(
        "{SELECT_DEAL}{extra} ORDER BY created_at ASC LIMIT {} OFFSET {}",
        limit_ph, offset_ph
    );

    let total: i64 = if stage.is_some() {
        sqlx::query_scalar::<_, i64>(&count_sql)
            .bind(stage.map(|s| s.display()))
            .fetch_one(db.pool())
            .await?
    } else {
        sqlx::query_scalar::<_, i64>(&count_sql)
            .fetch_one(db.pool())
            .await?
    };

    let deals: Vec<Deal> = if stage.is_some() {
        sqlx::query_as::<_, Deal>(&rows_sql)
            .bind(stage.map(|s| s.display()))
            .bind(per_page as i64)
            .bind(offset)
            .fetch_all(db.pool())
            .await?
    } else {
        sqlx::query_as::<_, Deal>(&rows_sql)
            .bind(per_page as i64)
            .bind(offset)
            .fetch_all(db.pool())
            .await?
    };

    Ok((deals, total))
}

/// Guarded partial update: the caller's `if_match` token must equal `updated_at`, which
/// doubles as the optimistic-lock version column (spec §5).
pub async fn update(
    db: &Db,
    id: &str,
    patch: DealPatch,
    if_match: &str,
) -> Result<UpdateOutcome, sqlx::Error> {
    let d = db.dialect();
    let p = |n: usize| d.ph(n);
    let now = now_rfc3339();

    let mut tx = db.pool().begin().await?;
    let result = {
        let conn = tx.as_mut();
        sqlx::query(&format!(
            "UPDATE deals SET company = COALESCE({}, company), contact = COALESCE({}, contact), value_cents = COALESCE({}, value_cents), updated_at = {} WHERE id = {} AND deleted_at IS NULL AND updated_at = {}",
            p(1), p(2), p(3), p(4), p(5), p(6)
        ))
        .bind(patch.company.as_deref())
        .bind(patch.contact.as_deref())
        .bind(patch.value_cents.map(|v| v as i64))
        .bind(&now)
        .bind(id)
        .bind(if_match)
        .execute(conn)
        .await?
    };

    if result.rows_affected() == 0 {
        // Stale token or missing row — distinguish with an existence check on a fresh
        // connection (read-only, so the open transaction is undisturbed and `tx` can be
        // rolled back below without any live borrow of the connection).
        let existing: i64 = sqlx::query_scalar::<_, i64>(&format!(
            "SELECT COUNT(*) FROM deals WHERE id = {} AND deleted_at IS NULL",
            p(1)
        ))
        .bind(id)
        .fetch_one(db.pool())
        .await?;
        tx.rollback().await?;
        return Ok(if existing == 0 {
            UpdateOutcome::NotFound
        } else {
            UpdateOutcome::Conflict
        });
    }

    let deal = {
        let conn = tx.as_mut();
        // Reborrow so `conn` outlives the audit write and is still available for the refetch.
        record(&mut *conn, db, id, EventKind::Updated, None, None).await?;
        sqlx::query_as::<_, Deal>(&format!("{SELECT_DEAL} AND id = {}", p(1)))
            .bind(id)
            .fetch_one(conn)
            .await?
    };
    tx.commit().await?;
    Ok(UpdateOutcome::Updated(deal))
}

/// Moves a deal to a new stage under the optimistic lock. Legality of the transition is
/// enforced upstream by `pipeline_core` (Phase 4); this function persists it and audits
/// ADVANCED vs RETURNED from direction, remembering where deals came from when they hit
/// a terminal stage so "Return" can bounce them back (spec §4).
pub async fn move_stage(
    db: &Db,
    id: &str,
    to: Stage,
    if_match: &str,
) -> Result<UpdateOutcome, sqlx::Error> {
    let d = db.dialect();
    let p = |n: usize| d.ph(n);
    let now = now_rfc3339();

    // `FOR UPDATE` serializes concurrent movers on Postgres; SQLite's transactions are
    // implicitly exclusive, so the lock clause is a no-op there by design.
    let lock = match d {
        Dialect::Postgres => " FOR UPDATE",
        Dialect::Sqlite => "",
    };

    let mut tx = db.pool().begin().await?;
    let current = {
        let conn = tx.as_mut();
        sqlx::query_scalar::<_, String>(&format!(
            "SELECT stage FROM deals WHERE id = {} AND deleted_at IS NULL{lock}",
            p(1)
        ))
        .bind(id)
        .fetch_optional(conn)
        .await?
    };

    // A missing row maps to 404 upstream (spec §5); invalid stage strings are prevented
    // by the schema CHECK, so `expect` below is safe.
    let current = match current {
        Some(stage) => stage,
        None => {
            tx.rollback().await?;
            return Ok(UpdateOutcome::NotFound);
        }
    };
    let from = Stage::from_display(&current).expect("stage column violates CHECK constraint");

    // Direction of travel: forward along the flow if `to` is exactly `from.next()`.
    let advanced = matches!(from.next().ok(), Some(n) if n == to);
    let remembered_from = if to.is_terminal() {
        Some(from.display())
    } else {
        None
    };

    let result = {
        let conn = tx.as_mut();
        sqlx::query(&format!(
            "UPDATE deals SET stage = {}, from_stage = {}, updated_at = {} WHERE id = {} AND deleted_at IS NULL AND updated_at = {}",
            p(1), p(2), p(3), p(4), p(5)
        ))
        .bind(to.display())
        .bind(remembered_from)
        .bind(&now)
        .bind(id)
        .bind(if_match)
        .execute(conn)
        .await?
    };

    if result.rows_affected() == 0 {
        let existing: i64 = sqlx::query_scalar::<_, i64>(&format!(
            "SELECT COUNT(*) FROM deals WHERE id = {} AND deleted_at IS NULL",
            p(1)
        ))
        .bind(id)
        .fetch_one(db.pool())
        .await?;
        tx.rollback().await?;
        return Ok(if existing == 0 {
            UpdateOutcome::NotFound
        } else {
            UpdateOutcome::Conflict
        });
    }

    let deal = {
        let conn = tx.as_mut();
        // Reborrow: the audit write consumes its reference, `conn` must survive for the refetch.
        record(
            &mut *conn,
            db,
            id,
            if advanced {
                EventKind::Advanced
            } else {
                EventKind::Returned
            },
            Some(from.display()),
            Some(to.display()),
        )
        .await?;
        sqlx::query_as::<_, Deal>(&format!("{SELECT_DEAL} AND id = {}", p(1)))
            .bind(id)
            .fetch_one(conn)
            .await?
    };
    tx.commit().await?;
    Ok(UpdateOutcome::Updated(deal))
}

/// Soft delete with a `deleted_at` marker (spec §5). Idempotent: deleting an already
/// deleted id is a no-op success, not an error.
pub async fn soft_delete(db: &Db, id: &str) -> Result<DeleteOutcome, sqlx::Error> {
    let p1 = db.dialect().ph(1);
    // No pre-read here: the UPDATE is race-tolerant on `deleted_at IS NULL`, and a
    // lost race falls through to a count-based NotFound/AlreadyDeleted resolution.

    let now = now_rfc3339();
    let mut tx = db.pool().begin().await?;
    let result = {
        let conn = tx.as_mut();
        sqlx::query(&format!(
            "UPDATE deals SET deleted_at = {} WHERE id = {} AND deleted_at IS NULL",
            db.dialect().ph(1),
            db.dialect().ph(2)
        ))
        .bind(&now)
        .bind(id)
        .execute(conn)
        .await?
    };

    if result.rows_affected() == 0 {
        tx.rollback().await?;
        // Nothing updated: either the id never existed (404) or a concurrent request
        // already soft-deleted it. Deleting twice is an idempotent no-op, so count
        // rows for this id to tell them apart.
        let exists: i64 =
            sqlx::query_scalar::<_, i64>(&format!("SELECT COUNT(*) FROM deals WHERE id = {}", p1))
                .bind(id)
                .fetch_one(db.pool())
                .await?;
        return Ok(if exists == 0 {
            DeleteOutcome::NotFound
        } else {
            DeleteOutcome::AlreadyDeleted
        });
    }

    let conn = tx.as_mut();
    record(conn, db, id, EventKind::Deleted, None, None).await?;
    tx.commit().await?;
    Ok(DeleteOutcome::Deleted)
}

/// Every live deal in stable order (created_at), no pagination — used by the
/// unpaginated `/api/v1/pipeline` board payload (spec §5).
pub async fn list_all(db: &Db) -> Result<Vec<Deal>, sqlx::Error> {
    // Engine-neutral: no placeholders, identical column order as SELECT_DEAL.
    const SQL: &str = "SELECT id, company, contact, value_cents, stage, from_stage, created_at, updated_at FROM deals WHERE deleted_at IS NULL ORDER BY created_at ASC, id ASC";
    sqlx::query_as::<_, Deal>(SQL).fetch_all(db.pool()).await
}

/// Per-stage count + total for the board header (spec §4/§5). Zero-fills every stage in
/// [`pipeline_core::ALL`] order so all five columns render even when empty.
pub async fn pipeline_summary(db: &Db) -> Result<Vec<StageSummary>, sqlx::Error> {
    // No placeholders. The two variants differ by exactly one cast: PostgreSQL's
    // SUM(BIGINT) resolves to NUMERIC, and sqlx 0.8's Any pool has no decoder for it
    // (the type isn't in AnyTypeInfo's whitelist); SQLite keeps SUM at 64-bit
    // integers already. Casting back to BIGINT on PG only is a no-op if a future
    // server ever returns BIGINT directly, so both branches stay safe.
    let sql: &str = match db.dialect() {
        Dialect::Postgres => {
            "SELECT stage, COUNT(*), SUM(value_cents)::BIGINT FROM deals WHERE deleted_at IS NULL GROUP BY stage"
        }
        Dialect::Sqlite => {
            "SELECT stage, COUNT(*), SUM(value_cents) FROM deals WHERE deleted_at IS NULL GROUP BY stage"
        }
    };

    let mut summary = Vec::with_capacity(pipeline_core::ALL.len());
    for stage in pipeline_core::ALL {
        summary.push(StageSummary {
            stage,
            count: 0,
            total_cents: 0,
        });
    }

    for row in sqlx::query(sql).fetch_all(db.pool()).await? {
        let name: &str = row.try_get(0)?;
        let count: i64 = row.try_get(1)?;
        let total: i64 = row.try_get(2)?; // SUM has no u64 codec on the `any` pool
        if let Some(idx) = summary.iter().position(|s| {
            s.stage == Stage::from_display(name).expect("stage column violates CHECK constraint")
        }) {
            summary[idx].count = count;
            summary[idx].total_cents =
                u64::try_from(total).expect("CHECK constraint keeps sums >= 0");
        }
    }

    Ok(summary)
}
