#![no_main]
//! Fuzz target: GPX parsing of GPS Logger exports (external file
//! input, potentially large/shared-storage provenance).
//! Invariant: never panics; if a fix is returned, lat/lon are the
//! last <trkpt> in the input (checked by property tests in
//! phonekit-domain tests/property.rs — here crash-freedom only,
//! plus finiteness of returned coordinates).

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Some(fix) = phonekit_domain::parse_last_gpx_point(text) {
        assert!(fix.lat.is_finite() && fix.lon.is_finite());
    }
    // OwnTracks-shaped JSON goes through serde in infra; the pure
    // half (last-point extraction) is what is fuzzed here.
});
