#![no_main]
//! Fuzz target: config parsing of external input (user-edited file).
//! Invariants: never panics on arbitrary text, for both the legacy
//! key=value parser and the canonical TOML parser.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let cfg = phonekit_domain::parse_config(text);
    // Parsed values respect domain bounds regardless of input.
    if let Some(q) = cfg.watch_quiet_secs {
        let _ = phonekit_domain::valid_quiet_secs(q);
    }
    if let Some((lat, lon, _)) = phonekit_domain::valid_geofence(&cfg) {
        assert!((-90.0..=90.0).contains(&lat));
        assert!((-180.0..=180.0).contains(&lon));
    }
    // Canonical TOML: invalid input returns None, never a panic.
    let _ = phonekit_infra::config_store::parse_toml_config(text);
});
