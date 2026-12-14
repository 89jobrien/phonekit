//! Kani proof harnesses (model-check dimension).
//!
//! Deliberately almost empty: nothing in phonekit is safety-critical
//! arithmetic on hostile input, and there is no `unsafe` anywhere in
//! the workspace. Property tests (tests/property.rs) cover these
//! invariants by sampling; Kani is only worth it where the proof is
//! cheaper than the sampling argument.
//!
//! TODO(testing/model-check): add harnesses only for:
//! 1. valid_tile zoom guard — `zoom > 19` must be checked before
//!    `1u32 << zoom`, or shift-overflow panics in debug builds.
//!    Harness: `let z: u32 = kani::any();` assert the function
//!    returns without panic for all z; assume nothing (the guard
//!    ordering is the invariant under proof, so do NOT assume
//!    z <= 19 in the harness or the proof proves nothing).
//! 2. parse_uptime_output day multiplication — `days * 86_400` can
//!    overflow u64 for absurd-but-parseable inputs (e.g. a 20-digit
//!    day count parses to u64::MAX-ish values). Either fix with
//!    checked/saturating arithmetic first (preferred — then prove
//!    the saturating version), or assume days <= realistic bound
//!    (uptime days for a phone: < 100_000) and document that the
//!    assume reflects a real domain constraint, not convenience.
//!
//! Run with `cargo kani` (not part of CI yet; see .github/workflows/ci.yml).
//! Harnesses live here behind #[cfg(kani)] so normal builds never
//! see the kani crate dependency.
