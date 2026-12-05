//! Wire shapes crossing the repository boundary (spec §4 column layout).
//!
//! Deliberately serde-free: JSON naming belongs to Phase 4 at the API edge. Row
//! decoding is positional because the `any` pool erases compile-time column kinds —
//! so the `SELECT` column order used in [`crate::deals`] must match each impl below.

use pipeline_core::{Cents, Stage};
use sqlx::any::AnyRow;
use sqlx::Error as SqlxError;
use sqlx::Row as _;

/// A live (non-deleted) deal. `from_stage` is the last stage remembered when a deal
/// entered Won/Lost, so "Return" can bounce it back to where it was (spec §4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deal {
    pub id: String,
    pub company: String,
    pub contact: String,
    pub value_cents: Cents,
    pub stage: Stage,
    pub from_stage: Option<Stage>,
    pub created_at: String,
    pub updated_at: String,
}

/// Per-stage board aggregate for the pipeline summary (spec §4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageSummary {
    pub stage: Stage,
    pub count: i64,
    pub total_cents: Cents,
}

/// Error carrier for a stage value that the schema CHECK rule should have prevented.
#[derive(Debug)]
struct UnknownStage(String);

impl std::fmt::Display for UnknownStage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "deals column held unexpected stage `{}`", self.0)
    }
}

impl std::error::Error for UnknownStage {}

fn stage_of(value: &str) -> Result<Stage, SqlxError> {
    Stage::from_display(value)
        .ok_or_else(|| SqlxError::Decode(Box::new(UnknownStage(value.to_owned()))))
}

impl<'r> sqlx::FromRow<'r, AnyRow> for Deal {
    fn from_row(row: &'r AnyRow) -> Result<Self, SqlxError> {
        let id: String = row.try_get(0)?;
        let company: String = row.try_get(1)?;
        let contact: String = row.try_get(2)?;
        // The `any` pool has no u64 codec, so value_cents crosses as i64 and is widened
        // here — the schema CHECK keeps it inside [0, 1e12] on both engines.
        let cents: i64 = row.try_get(3)?;
        let value_cents = u64::try_from(cents).expect("CHECK constraint keeps value_cents >= 0");
        let stage_raw: &str = row.try_get(4)?;
        let from_raw: Option<String> = row.try_get(5)?;
        let created_at: String = row.try_get(6)?;
        let updated_at: String = row.try_get(7)?;
        Ok(Self {
            id,
            company,
            contact,
            value_cents,
            stage: stage_of(stage_raw)?,
            from_stage: from_raw.as_deref().map(stage_of).transpose()?,
            created_at,
            updated_at,
        })
    }
}
