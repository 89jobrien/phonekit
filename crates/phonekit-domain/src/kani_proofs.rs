//! Kani proof harnesses (model-check dimension).
//!
//! Deliberately almost empty: nothing in phonekit is safety-critical
//! arithmetic on hostile input, and there is no `unsafe` in production
//! code anywhere in the workspace (tests use `unsafe` only for
//! environment mutation, which edition 2024 requires). Property tests
//! (tests/property.rs) cover these invariants by sampling; Kani is only
//! worth it where the proof is cheaper than the sampling argument.
//!
//! Two harnesses, both small enough to verify without assumptions:
//! 1. `valid_tile` zoom guard: symbolic `u32` zoom, no assumption about
//!    the bound. The invariant is the guard ordering (`zoom > 19` before
//!    `1u32 << zoom`), so assuming `z <= 19` would prove nothing.
//! 2. `uptime_secs`: symbolic `u64` components. The saturating
//!    arithmetic introduced in issue #8 must never overflow-panic, for
//!    any parseable input.
//!
//! Run with `cargo kani -p phonekit-domain` (not part of CI yet; see
//! .github/workflows/ci.yml). Harnesses live here behind `#[cfg(kani)]`
//! so normal builds never see the kani crate dependency.
//!
//! No `#[kani::unwind]` bound is needed: neither harness has a loop
//! over symbolic data.

/// `valid_tile` must never panic: the zoom guard runs before the shift.
#[kani::proof]
fn valid_tile_zoom_guard_never_panics() {
    let zoom: u32 = kani::any();
    let x: u32 = kani::any();
    let y: u32 = kani::any();
    let _ = crate::valid_tile(zoom, x, y);
}

/// Saturating uptime arithmetic never overflows, regardless of how
/// absurd the parsed components are.
#[kani::proof]
fn uptime_secs_never_overflows() {
    let days: u64 = kani::any();
    let hours: u64 = kani::any();
    let minutes: u64 = kani::any();
    let secs = crate::render::uptime_secs(days, hours, minutes);
    // Saturation clamps at u64::MAX; it can never wrap around to a
    // smaller value than the day contribution alone.
    kani::assert(
        secs >= days.saturating_mul(86_400),
        "uptime seconds wrapped below the day contribution",
    );
}
