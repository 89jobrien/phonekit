//! Integration tests (testing dimension 6): binary-level seams
//! between composition root, HTTP adapter, filesystem store.
//!
//! TODO(testing/integration): spawn the real binary with
//! HOME=<tempdir> and a phonekit.toml pointing serve_addr at an
//! ephemeral localhost port, then exercise the wiring — NOT the
//! logic (unit/property tests own the logic). Blockers first:
//! - serve_addr currently comes from ~/.phonekit.toml via
//!   read_config (phonekit-infra); test must write that file
//!   before spawn and wait for /healthz instead of sleeping.
//! - HTTP reads one 8 KiB chunk; keep bodies small in tests
//!   until the Content-Length read lands (phonekit-infra
//!   http/mod.rs stub).
//!
//! Cases:
//! 1. GET /healthz -> 200 "ok" (process wiring + bind).
//! 2. POST /owntracks with a JSON fix -> 200; owntracks-last.json
//!    written; second POST within 100 ft of the first appends NO
//!    second history line (end-to-end: handler -> dedupe rule ->
//!    history file). Third POST >100 ft away appends one line.
//! 3. POST /settings with device_name + watch_quiet_secs=99999
//!    -> 200 and ~/.phonekit.toml contains clamped 3600
//!    (end-to-end: form parse -> validation -> TOML write).
//! 4. GET /status.json after owntracks post -> location field
//!    present (proves latest_location sees what the handler wrote).
//! 5. POST /owntracks with a newer fix, then replay the older fix
//!    verbatim (same tst — the 2026-12-12 stale-GPS incident, where
//!    OwnTracks republished its cached fix every 2 minutes for 16h)
//!    -> 200, but owntracks-last.json still holds the newer fix and
//!    history gained no line (stale-replay guard in the handler).
//!    The predicate itself is unit-tested in phonekit-domain
//!    (`is_stale_fix`); this case covers the handler wiring once the
//!    spawn harness above exists. Until then there is no correct
//!    end-to-end seam for case 5 — noted deliberately rather than
//!    faked with a logic-only test.
//!
//! Manual substitute today: `phonekit-mac smoke` against the
//! deployed phone (README). These tests do not replace it —
//! smoke covers the real Termux environment; this covers the
//! wiring regression net in CI.

#[test]
#[ignore = "TODO(testing/integration): implement binary-spawn harness per module docs"]
fn serve_healthz_and_owntracks_dedupe_end_to_end() {
    let _bin = env!("CARGO_BIN_EXE_phonekit");
    todo!("spawn with temp HOME, wait /healthz, run cases 1-4")
}

#[test]
#[ignore = "TODO(testing/integration): implement binary-spawn harness per module docs"]
fn owntracks_stale_replay_does_not_rewind_location() {
    todo!("spawn with temp HOME, POST newer fix, replay older fix, assert last.json unchanged (case 5)")
}

#[test]
#[ignore = "TODO(testing/integration): implement binary-spawn harness per module docs"]
fn settings_post_clamps_and_writes_toml_end_to_end() {
    todo!("spawn with temp HOME, POST /settings watch_quiet_secs=99999, assert TOML=3600")
}
