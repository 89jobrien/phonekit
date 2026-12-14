#![no_main]
//! Fuzz target: procps `uptime` output parsing.
//! Invariant: never panics. Known suspect: extremely large day
//! counts overflow `days * 86_400` in debug builds (panic) —
//! either the fuzzer finds it (good: fix with checked arithmetic,
//! add regression) or it is fixed beforehand. See kani_proofs.rs
//! TODO 2 in phonekit-domain for the proof-side treatment.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let _secs = phonekit_domain::parse_uptime_output(text);
    // Battery log line parsing shares the never-panic contract.
    let _ = phonekit_domain::parse_battery_levels(text);
});
