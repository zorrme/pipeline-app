//! `pipeline-core` — pure domain logic shared by the API and (later) background jobs.
//!
//! Stage state machine (`Lead → Qualified → Proposal → Won`, `Lost` branch), money
//! formatting, and validation constants mirroring the DB CHECK constraints. This crate
//! is deliberately dependency-free: no I/O, no framework. Serde derives get added at
//! serialization boundaries in Phase 3/4, not here.
//!
//! The state machine is server-authoritative: API handlers call these functions and
//! never re-implement transition rules.

use std::fmt;

/* ==================== Stages ==================== */

/// Pipeline stages. `Lost` is a branch stage — it is not part of the linear flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Lead,
    Qualified,
    Proposal,
    Won,
    Lost,
}

/// Forward order used for "advance" transitions and board grouping.
pub const FLOW: [Stage; 4] = [Stage::Lead, Stage::Qualified, Stage::Proposal, Stage::Won];

/// All stages in board display order (Lost last).
pub const ALL: [Stage; 5] = [
    Stage::Lead,
    Stage::Qualified,
    Stage::Proposal,
    Stage::Won,
    Stage::Lost,
];

impl Stage {
    /// Canonical representation in API/DB payloads. Round-trips via [`from_display`].
    pub fn display(self) -> &'static str {
        match self {
            Stage::Lead => "Lead",
            Stage::Qualified => "Qualified",
            Stage::Proposal => "Proposal",
            Stage::Won => "Won",
            Stage::Lost => "Lost",
        }
    }

    /// Parse a stage name from the wire format. Returns `None` for anything else.
    pub fn from_display(s: &str) -> Option<Stage> {
        ALL.iter().copied().find(|st| st.display() == s)
    }

    /// Terminal stages cannot advance; they leave only via [`exit_terminal`].
    pub fn is_terminal(self) -> bool {
        matches!(self, Stage::Won | Stage::Lost)
    }

    /// Advance one step along the flow.
    ///
    /// Errors with [`CoreError::NotAdvanceable`] when already at Won/Lost.
    /// Retry-safe by contract: the API layer compares against the target stage
    /// before calling this and returns 200 when the deal is already there.
    pub fn next(&self) -> Result<Stage, CoreError> {
        let i = self.flow_index().ok_or(CoreError::NotAdvanceable)?;
        FLOW.get(i + 1).copied().ok_or(CoreError::NotAdvanceable)
    }

    /// One step back along the flow.
    ///
    /// Errors with [`CoreError::NoReturnPath`] at Lead. Terminal stages must use
    /// [`exit_terminal`] instead (that path consults the remembered `from_stage`);
    /// calling this on them is rejected rather than silently jumping around.
    pub fn previous(&self) -> Result<Stage, CoreError> {
        if self.is_terminal() {
            return Err(CoreError::NoReturnPath);
        }
        let i = self.flow_index().ok_or(CoreError::NoReturnPath)?;
        if i == 0 {
            return Err(CoreError::NoReturnPath);
        }
        Ok(FLOW[i - 1])
    }

    /// Exit a terminal stage: the remembered `from_stage`, else the Lead fallback.
    ///
    /// The fallback mirrors v1 behavior for deals whose origin is unknown (e.g. a
    /// seeded Lost deal). Callers must ensure [`is_terminal`] first.
    pub fn exit_terminal(self, from: Option<Stage>) -> Stage {
        debug_assert!(self.is_terminal());
        from.unwrap_or(Stage::Lead)
    }

    fn flow_index(&self) -> Option<usize> {
        FLOW.iter().position(|s| *s == *self)
    }
}

/* ==================== Errors ==================== */

/// Domain-level failures of stage transitions. Mapped to API error codes in Phase 4;
/// [`code`] keeps the contract strings single-sourced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreError {
    /// Deal sits at Won or Lost — no forward step exists.
    NotAdvanceable,
    /// No earlier stage to return to (Lead), or a terminal stage routed through `previous`.
    NoReturnPath,
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CoreError::NotAdvanceable => {
                write!(f, "cannot advance: deal is already at Won or Lost")
            }
            CoreError::NoReturnPath => write!(f, "no earlier stage to return to"),
        }
    }
}

// Makes `?` propagation work in any `Result` context, not just std's.
impl std::error::Error for CoreError {}

impl CoreError {
    /// Machine-readable code used in API error envelopes.
    pub fn code(&self) -> &'static str {
        match self {
            CoreError::NotAdvanceable => "NOT_ADVANCEABLE",
            CoreError::NoReturnPath => "NO_RETURN_PATH",
        }
    }
}

/* ==================== Money ==================== */

/// Deal value in integer cents — no float drift. The DB CHECK bounds it to
/// `[0, VALUE_CENTS_MAX]`; `u64` makes negatives unrepresentable at the type level.
pub type Cents = u64;

/// Upper bound mirrored by the `deals.value_cents` CHECK constraint (keep in sync).
pub const VALUE_CENTS_MAX: u64 = 1_000_000_000_000;

/// Formats cents as dollars with thousands separators and no decimals, e.g.
/// `$12,750`.
///
/// ```rust
/// use pipeline_core::to_display;
/// assert_eq!(to_display(12_750), "$12,750");
/// assert_eq!(to_display(96_000), "$96,000");
/// ```
pub fn to_display(cents: Cents) -> String {
    // `cents.to_string()` emits ASCII digits only (u64 can't be negative), so byte
    // indexing is exact here.
    let digits = cents.to_string();
    let len = digits.len();
    let mut out = String::with_capacity(len + 4);
    for i in 0..len {
        // Separator goes between digits when the right-edge distance is a multiple of 3
        // and we're not already at the last digit.
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digits.as_bytes()[i] as char);
    }
    let mut s = String::with_capacity(out.len() + 1);
    s.push('$');
    s.push_str(&out);
    s
}

/* ==================== Validation constants ==================== */

/// API/form-side limits mirroring the `deals` CHECK constraints. Change both together.
pub mod validation {
    pub const COMPANY_MIN_LEN: usize = 1;
    pub const COMPANY_MAX_LEN: usize = 200;
    pub const CONTACT_MIN_LEN: usize = 1;
    pub const CONTACT_MAX_LEN: usize = 100;
    pub const VALUE_CENTS_MIN: u64 = 0; // enforced by CHECK >= 0 + the Cents type
    pub const PAGE_SIZE_MAX: u32 = 100;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forward_walk_reaches_won() {
        let mut s = Stage::Lead;
        for _ in 0..3 {
            s = s.next().unwrap();
        }
        assert_eq!(s, Stage::Won);
        assert_eq!(Stage::Qualified.next().unwrap(), Stage::Proposal);
    }

    #[test]
    fn terminal_stages_do_not_advance() {
        assert_eq!(Stage::Won.next(), Err(CoreError::NotAdvanceable));
        assert_eq!(Stage::Lost.next(), Err(CoreError::NotAdvanceable));
    }

    #[test]
    fn backward_walk_steps_one_at_a_time() {
        assert_eq!(Stage::Qualified.previous().unwrap(), Stage::Lead);
        assert_eq!(Stage::Proposal.previous().unwrap(), Stage::Qualified);
    }

    #[test]
    fn lead_has_no_previous_stage() {
        assert_eq!(Stage::Lead.previous(), Err(CoreError::NoReturnPath));
    }

    #[test]
    fn previous_rejects_terminal_stages() {
        // Terminals leave via exit_terminal, never through the flow walker.
        assert_eq!(Stage::Won.previous(), Err(CoreError::NoReturnPath));
        assert_eq!(Stage::Lost.previous(), Err(CoreError::NoReturnPath));
    }

    #[test]
    fn exit_terminal_uses_remembered_stage_else_falls_back_to_lead() {
        assert_eq!(
            Stage::Won.exit_terminal(Some(Stage::Proposal)),
            Stage::Proposal
        );
        assert_eq!(
            Stage::Lost.exit_terminal(Some(Stage::Qualified)),
            Stage::Qualified
        );
        // Unknown origin → Lead fallback (covers the seeded Lost deal).
        assert_eq!(Stage::Won.exit_terminal(None), Stage::Lead);
        assert_eq!(Stage::Lost.exit_terminal(None), Stage::Lead);
    }

    #[test]
    fn display_round_trips_all_stages() {
        for st in ALL {
            assert_eq!(Stage::from_display(st.display()), Some(st));
        }
        assert_eq!(Stage::from_display("lead"), None); // wire format is exact case
    }

    #[test]
    fn money_formats_with_thousands_separators() {
        assert_eq!(to_display(0), "$0");
        assert_eq!(to_display(1), "$1");
        assert_eq!(to_display(999), "$999");
        assert_eq!(to_display(1_000), "$1,000");
        // v1 seed values must format exactly as the static app did:
        assert_eq!(to_display(24_000), "$24,000");
        assert_eq!(to_display(68_500), "$68,500");
        assert_eq!(to_display(12_750), "$12,750");
        assert_eq!(to_display(96_000), "$96,000");
        assert_eq!(to_display(31_200), "$31,200");
        assert_eq!(to_display(1_000_000), "$1,000,000");
    }

    #[test]
    fn validation_bounds_match_schema() {
        use validation::*;
        assert_eq!(COMPANY_MAX_LEN, 200);
        assert_eq!(CONTACT_MAX_LEN, 100);
        assert_eq!(VALUE_CENTS_MAX, 1_000_000_000_000);
        assert_eq!(PAGE_SIZE_MAX, 100);
    }

    #[test]
    fn error_codes_match_api_contract() {
        assert_eq!(CoreError::NotAdvanceable.code(), "NOT_ADVANCEABLE");
        assert_eq!(CoreError::NoReturnPath.code(), "NO_RETURN_PATH");
    }
}
