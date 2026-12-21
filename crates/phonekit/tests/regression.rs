//! Regression tests (testing dimension 7): permanent. Every bug
//! that reaches the deployed phone gets a minimal failing test
//! here BEFORE the fix lands, and the test is never deleted —
//! if behaviour changes intentionally later, update the test with
//! a comment naming the change, do not remove it.
//!
//! Seeded cases (each failed before its fix):
//! - gpx_non_finite_coordinate_is_rejected: fuzz crash 450cee27,
//!   `lon="-79.e3100"` parsed to -inf (fixed in location range check).
//! - broken_toml_config_does_not_fall_back_to_legacy: a malformed
//!   ~/.phonekit.toml was silently skipped in favour of
//!   ~/.phonekit.conf (fixed by FileConfigStore returning Err and
//!   read_config logging it).
//!
//! Other permanent regression-shaped tests live with their modules:
//! - domain: battery_alert_low_battery_crossing (crossing-only alerts,
//!   no repeat while below threshold)
//! - domain: status_html_escapes_note_names (XSS via note filename)
//! - domain: valid_tile_bounds (zoom 15/19/20 guard ordering)
//! - domain: changing_snapshot_restarts_quiet_window (FUSE polling
//!   must not sync mid-write)
//! - domain: parse_last_gpx_point_rejects_non_finite_coords
//! - infra: broken_toml_is_an_error_not_a_silent_fallback

use std::path::PathBuf;
use std::process::Command;

fn temp_home(label: &str) -> PathBuf {
    let home = std::env::temp_dir().join(format!(
        "phonekit-regression-{}-{label}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).expect("create temp HOME");
    home
}

#[test]
fn gpx_non_finite_coordinate_is_rejected() {
    // Fuzz crash 450cee27: the exponent overflows f64 to -inf.
    let crash = r#"<gpx><trk><trksegpt l><trkpt lat="T12:00:00Z</time></trk<g<gpx><trkM><px><trk><trkseg><trkpt lat="gpx3026-12-12T00:></rk><trkseg><trkpt lat="34.4900" lon="-79.e3100"x>
"#;
    assert_eq!(phonekit_domain::parse_last_gpx_point(crash), None);
}

#[test]
fn broken_toml_config_does_not_fall_back_to_legacy() {
    let home = temp_home("config");
    std::fs::write(home.join(".phonekit.toml"), "not = [valid").expect("write broken TOML");
    std::fs::write(home.join(".phonekit.conf"), "device_name=Legacy\n")
        .expect("write legacy config");

    let output = Command::new(env!("CARGO_BIN_EXE_phonekit"))
        .arg("status")
        .env("HOME", &home)
        .output()
        .expect("run phonekit status");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        stderr.contains("config:"),
        "a broken TOML file must be surfaced, stderr was: {stderr}"
    );
    assert!(
        !stdout.contains("Legacy"),
        "legacy config must not be used when the TOML file exists but is broken: {stdout}"
    );

    let _ = std::fs::remove_dir_all(&home);
}
