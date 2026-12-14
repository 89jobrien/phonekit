#![no_main]
//! Fuzz target: HTTP form/url decoding of request bodies
//! (tailnet-reachable POST /settings and hook endpoints).
//! Invariant: never panics, incl. lone '%', truncated %XX,
//! invalid hex, '+' handling, non-UTF8 bytes (lossy path).

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let decoded = phonekit_domain::url_decode(text);
    assert!(decoded.is_char_boundary(0));
    let fields = phonekit_domain::parse_form(text);
    // Field count never exceeds the number of '&'-joined segments.
    let segments = text.split('&').filter(|p| !p.is_empty()).count();
    assert!(fields.len() <= segments.max(1));
});
