#![no_main]
//! Fuzz target: legacy key=value config parsing (user-edited file).
//! Invariant: never panics on arbitrary text. Callback TODO: also
//! fuzz phonekit-infra's TOML config parse once it is an exposed
//! function (today parse_toml_config is private in infra lib.rs
//! and errors are silently swallowed — see config_store stub).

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
});
