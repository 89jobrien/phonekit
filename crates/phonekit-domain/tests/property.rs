//! Property tests (testing dimension 2: input space understood,
//! invariants sampled across all valid inputs).
//!
//! TODO(testing/property): add `proptest = "1"` to dev-dependencies
//! in this crate's Cargo.toml (placeholder comment already there),
//! then replace each ignored placeholder below with a proptest!
//! block asserting the named invariant. Commit any
//! proptest-regressions/*.txt verbatim — found counterexamples are
//! permanent, never delete them.
//!
//! Candidates, with the invariant to assert (not specific values):
//! - parse_uptime_output: never panics on arbitrary &str; parsed
//!   seconds are consistent ("2 days, 3:04" == 2*86400+3*3600+4*60
//!   for generated components). Watch the `days * 86_400` overflow
//!   (lib.rs parse_uptime_output) — generate large day counts and
//!   expect saturation/fix, see kani_proofs.rs TODO 2.
//! - rename_target: output never in the pre-call `taken` set, and
//!   output is always inserted; second call with same datetime
//!   yields a different name; ext is lowercased.
//! - valid_tile/map_tile: for zoom <= 19 (strategy 0..=19u32) and
//!   lat in -85..=85, lon in -180..=180: fractions in [0,1),
//!   tx/ty < 2^zoom, valid_tile agrees. Strategy 20..=64u32 for
//!   valid_tile zoom values: always false, never panics (the
//!   guard-ordering invariant; Kani version in kani_proofs.rs).
//! - url_decode/parse_form: never panic on arbitrary &str incl.
//!   lone '%', truncated escapes, non-UTF8-adjacent bytes via
//!   lossy conversion; parse_form preserves pair order/count of
//!   '&'-separated non-empty segments.
//! - trip_miles: total >= today >= 0; result invariant under input
//!   permutation (function sorts by epoch); appending a later fix
//!   never decreases total.
//! - parse_config (legacy): never panics on arbitrary text;
//!   round-trip via phonekit-infra write_config is an infra-side
//!   property (see config_store stub) — here assert only that
//!   generated key=value lines parse to the generated values for
//!   the scalar fields (device_name without '=' or newline).
//! - parse_last_gpx_point: never panics on arbitrary text; when
//!   it returns Some, lat/lon came from the *last* <trkpt> in the
//!   input (generate multi-point GPX with known last point).
//! - newer_than: output sorted, every element's mtime > cutoff,
//!   and output is exactly the snapshot filtered by that rule.
//! - WatchState: after observe() emits a non-empty change set,
//!   an immediate identical observe() emits nothing (state-machine
//!   invariant; sequence strategy over snapshot edits).

#[allow(unused_imports)]
use phonekit_domain::*;

#[test]
#[ignore = "TODO(testing/property): wire proptest, see module docs"]
fn prop_uptime_never_panics() {
    todo!("proptest: arbitrary &str, assert no panic + component sum")
}

#[test]
#[ignore = "TODO(testing/property): wire proptest, see module docs"]
fn prop_rename_target_collision_free() {
    todo!("proptest: result not in taken, result inserted, ext lowercase")
}

#[test]
#[ignore = "TODO(testing/property): wire proptest, see module docs"]
fn prop_valid_tile_and_map_tile_bounds() {
    todo!("proptest: zoom 0..=64, frac in [0,1), tx,ty < 2^zoom for zoom<=19")
}

#[test]
#[ignore = "TODO(testing/property): wire proptest, see module docs"]
fn prop_url_decode_and_parse_form_never_panic() {
    todo!("proptest: arbitrary &str incl lone %, order preserved")
}

#[test]
#[ignore = "TODO(testing/property): wire proptest, see module docs"]
fn prop_trip_miles_total_ge_today_and_permutation_invariant() {
    todo!("proptest: generated LocationFix sequences")
}

#[test]
#[ignore = "TODO(testing/property): wire proptest, see module docs"]
fn prop_parse_config_never_panics() {
    todo!("proptest: arbitrary text; scalar round-trip for generated lines")
}

#[test]
#[ignore = "TODO(testing/property): wire proptest, see module docs"]
fn prop_parse_last_gpx_point_never_panics() {
    todo!("proptest: arbitrary text; generated multi-point GPX, last wins")
}

#[test]
#[ignore = "TODO(testing/property): wire proptest, see module docs"]
fn prop_watch_state_no_double_emission() {
    todo!("proptest: snapshot-edit sequences, emitted set never re-emitted unchanged")
}
