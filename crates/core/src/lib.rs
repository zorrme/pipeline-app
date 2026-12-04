//! `pipeline-core` — pure domain logic shared by the API and (later) background jobs.
//!
//! Phase 2 fills in:
//! - the stage state machine (`Lead → Qualified → Proposal → Won`, `Lost` branch)
//!   including terminal "Return to pipeline" rules and the null `from_stage` fallback
//! - money helpers (cents ↔ display formatting) shared with validation constants
//!
//! This crate is deliberately dependency-free: domain logic never touches I/O.
