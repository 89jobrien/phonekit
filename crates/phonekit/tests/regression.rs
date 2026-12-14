//! Regression tests (testing dimension 7): permanent. Every bug
//! that reaches the deployed phone gets a minimal failing test
//! here BEFORE the fix lands, and the test is never deleted —
//! if behaviour changes intentionally later, update the test with
//! a comment naming the change, do not remove it.
//!
//! TODO(testing/regression): seed with the cases below as they are
//! reproduced. Existing tests that already encode past-bug-shaped
//! behaviour (keep in place, they are permanent too):
//! - domain: battery_alert_transitions (crossing-only alerts, no
//!   repeat while below threshold)
//! - domain: status_html_escapes_note_names (XSS via note filename)
//! - domain: valid_tile bounds at zoom 15/19/20
//! - domain: changing_snapshot_restarts_quiet_window (FUSE polling
//!   must not sync mid-write)
//!
//! TODO: add cases here for bugs found in the currently untested
//! surface (crates/phonekit main.rs orchestration, infra
//! handle_stream): first candidates are request-body truncation
//! at 8 KiB, TOML parse failure silently falling back to legacy
//! config, and marker-file cutoff in sync_all_now pushing the
//! wrong incremental set. Reproduce each as a failing test first.

#[test]
#[ignore = "TODO(testing/regression): add first case when the next production bug is reproduced"]
fn placeholder_first_reproduced_bug() {
    todo!("reproduce bug -> failing test -> fix -> green, permanently")
}
