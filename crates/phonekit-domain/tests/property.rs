//! Property tests (testing dimension 2: input space understood,
//! invariants sampled across all valid inputs).
//!
//! Counterexamples are permanent: proptest writes failing seeds to
//! `proptest-regressions/*.txt`; commit them verbatim, never delete.

use phonekit_domain::*;
use proptest::prelude::*;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

fn fix_at(lat: f64, lon: f64, tst: u64) -> LocationFix {
    LocationFix {
        lat,
        lon,
        time: tst.to_string(),
        tst_epoch: Some(tst),
        speed_mps: None,
        course_deg: None,
    }
}

proptest! {
    // -- parse_uptime_output ------------------------------------------------

    #[test]
    fn prop_uptime_never_panics(text in ".*") {
        let _ = parse_uptime_output(&text);
    }

    #[test]
    fn prop_uptime_component_sum(
        days in 0u64..1_000_000,
        hours in 0u64..10_000,
        minutes in 0u64..60,
    ) {
        let text = format!("12:00 up {days} days, {hours}:{minutes:02},");
        let expected = days * 86_400 + hours * 3_600 + minutes * 60;
        prop_assert_eq!(parse_uptime_output(&text), expected);
    }

    #[test]
    fn prop_uptime_saturates_instead_of_overflowing(
        days in any::<u64>(),
        hours in any::<u64>(),
        minutes in any::<u64>(),
    ) {
        let text = format!("x up {days} days, {hours}:{minutes},");
        let expected = days
            .saturating_mul(86_400)
            .saturating_add(hours.saturating_mul(3_600))
            .saturating_add(minutes.saturating_mul(60));
        prop_assert_eq!(parse_uptime_output(&text), expected);
    }

    // -- rename_target ------------------------------------------------------

    #[test]
    fn prop_rename_target_collision_free(
        datetime in "[0-9: -]{0,20}",
        ext in "[A-Za-z0-9]{0,5}",
        taken in prop::collection::hash_set("[a-z0-9_.]{0,12}", 0..20),
    ) {
        let mut taken = taken;
        let before = taken.clone();
        let first = rename_target(&datetime, &ext, &mut taken);
        prop_assert!(!before.contains(&first));
        prop_assert!(taken.contains(&first));
        prop_assert_eq!(taken.len(), before.len() + 1);
        prop_assert!(first.ends_with(&ext.to_ascii_lowercase()));
        let second = rename_target(&datetime, &ext, &mut taken);
        prop_assert_ne!(first, second);
    }

    // -- valid_tile / map_tile ----------------------------------------------

    #[test]
    fn prop_valid_tile_and_map_tile_bounds(
        zoom in 0u32..=19,
        lat in -85.0..85.0f64,
        lon in -180.0..180.0f64,
    ) {
        let (tx, ty, frac_x, frac_y) = map_tile(lat, lon, zoom);
        prop_assert!((0.0..1.0).contains(&frac_x));
        prop_assert!((0.0..1.0).contains(&frac_y));
        prop_assert!(tx < (1u32 << zoom));
        prop_assert!(ty < (1u32 << zoom));
        prop_assert!(valid_tile(zoom, tx, ty));
    }

    #[test]
    fn prop_valid_tile_rejects_high_zoom(zoom in 20u32..=64, x in any::<u32>(), y in any::<u32>()) {
        prop_assert!(!valid_tile(zoom, x, y));
    }

    #[test]
    fn prop_valid_tile_never_panics(zoom in any::<u32>(), x in any::<u32>(), y in any::<u32>()) {
        let _ = valid_tile(zoom, x, y);
    }

    // -- url_decode / parse_form -------------------------------------------

    #[test]
    fn prop_url_decode_never_panics(text in ".*") {
        let _ = url_decode(&text);
    }

    #[test]
    fn prop_parse_form_never_panics(body in ".*") {
        let pairs = parse_form(&body);
        let segments = body.split('&').filter(|p| !p.is_empty()).count();
        prop_assert_eq!(pairs.len(), segments);
    }

    #[test]
    fn prop_parse_form_roundtrips_plain_pairs(
        pairs in prop::collection::vec(("[A-Za-z0-9_.-]{1,8}", "[A-Za-z0-9_.-]{0,8}"), 0..10),
    ) {
        let body = pairs
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        prop_assert_eq!(parse_form(&body), pairs);
    }

    // -- trip_miles ---------------------------------------------------------

    #[test]
    fn prop_trip_miles_bounds_and_permutation(
        points in prop::collection::vec((-85.0..85.0f64, -180.0..180.0f64, 0u64..1_000_000), 0..8),
    ) {
        // Unique timestamps: with ties the stable sort could pair
        // different neighbours under permutation, and float addition
        // order would no longer be identical.
        let fixes: Vec<LocationFix> = points
            .iter()
            .enumerate()
            .map(|(i, (lat, lon, t))| fix_at(*lat, *lon, i as u64 * 1_000_000 + t % 1_000_000))
            .collect();
        let now = 100_000_000;
        let (today, total) = trip_miles(&fixes, now);
        prop_assert!(today >= 0.0);
        prop_assert!(total + 1e-9 >= today);
        prop_assert!(total.is_finite());
        let mut reversed = fixes.clone();
        reversed.reverse();
        let (today2, total2) = trip_miles(&reversed, now);
        prop_assert!((total - total2).abs() < 1e-9);
        prop_assert!((today - today2).abs() < 1e-9);
        let mut extended = fixes.clone();
        extended.push(fix_at(10.0, 10.0, now + 1));
        let (_, total3) = trip_miles(&extended, now);
        prop_assert!(total3 + 1e-9 >= total);
    }

    // -- parse_config -------------------------------------------------------

    #[test]
    fn prop_parse_config_never_panics(text in ".*") {
        let _ = parse_config(&text);
    }

    #[test]
    fn prop_parse_config_scalar_roundtrip(
        name in "[A-Za-z0-9_.-]{1,20}",
        quiet in any::<u64>(),
        tile in any::<bool>(),
    ) {
        let text = format!(
            "device_name={name}\nwatch_quiet_secs={quiet}\npage_refresh_secs={quiet}\ntile_fetch_enabled={tile}\n"
        );
        let cfg = parse_config(&text);
        prop_assert_eq!(cfg.device_name.as_deref(), Some(name.as_str()));
        prop_assert_eq!(cfg.watch_quiet_secs, Some(quiet));
        prop_assert_eq!(cfg.page_refresh_secs, Some(quiet));
        prop_assert_eq!(cfg.tile_fetch_enabled, tile);
    }

    // -- parse_last_gpx_point ----------------------------------------------

    #[test]
    fn prop_parse_last_gpx_point_never_panics(text in ".*") {
        let _ = parse_last_gpx_point(&text);
    }

    #[test]
    fn prop_parse_last_gpx_point_returns_in_range(text in ".*") {
        if let Some(fix) = parse_last_gpx_point(&text) {
            prop_assert!((-90.0..=90.0).contains(&fix.lat));
            prop_assert!((-180.0..=180.0).contains(&fix.lon));
        }
    }

    #[test]
    fn prop_parse_last_gpx_point_takes_last(
        first in (-85.0..85.0f64, -180.0..180.0f64),
        last in (-85.0..85.0f64, -180.0..180.0f64),
    ) {
        let (lat1, lon1) = first;
        let (lat2, lon2) = last;
        let gpx = format!(
            "<gpx><trk><trkseg>\
             <trkpt lat=\"{lat1}\" lon=\"{lon1}\"><time>2025-01-01T00:00:00Z</time></trkpt>\
             <trkpt lat=\"{lat2}\" lon=\"{lon2}\"><time>2025-01-01T00:01:00Z</time></trkpt>\
             </trkseg></trk></gpx>"
        );
        let fix = parse_last_gpx_point(&gpx).expect("two well-formed trkpt points");
        prop_assert!((fix.lat - lat2).abs() < 1e-12);
        prop_assert!((fix.lon - lon2).abs() < 1e-12);
    }

    // -- WatchState ---------------------------------------------------------

    #[test]
    fn prop_watch_state_no_double_emission(
        snapshots in prop::collection::vec(snapshot_strategy(), 1..6),
    ) {
        let mut state = WatchState::new(Duration::from_secs(0));
        state.prime(Snapshot::new());
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        for snap in snapshots {
            let changed = state.observe(snap.clone(), now);
            if !changed.is_empty() {
                prop_assert!(changed.windows(2).all(|w| w[0] <= w[1]));
                prop_assert!(changed.iter().all(|p| snap.contains_key(p)));
                let again = state.observe(snap, now + Duration::from_secs(1));
                prop_assert!(again.is_empty());
            }
        }
    }
}

fn snapshot_strategy() -> impl Strategy<Value = Snapshot> {
    prop::collection::hash_map("[a-z]{1,4}", (0u64..100, 0u64..100), 0..5).prop_map(|entries| {
        entries
            .into_iter()
            .map(|(path, (size, secs))| {
                (
                    PathBuf::from(path),
                    (size, SystemTime::UNIX_EPOCH + Duration::from_secs(secs)),
                )
            })
            .collect::<Snapshot>()
    })
}
