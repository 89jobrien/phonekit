//! phonekit domain layer: pure business logic and port traits.
//!
//! Dependency rule: this crate depends on no infrastructure and no
//! external crates. Adapters (phonekit-infra) implement the ports
//! declared here; the binary crate (phonekit) wires them together.
//!
//! One module per reason to change: watch, battery, location, config,
//! render, ports, services (with services/status for status assembly).
//! This file keeps `PhonekitError` and re-exports every moved item, so
//! the crate-root API is unchanged.

pub mod battery;
pub mod config;
pub mod location;
pub mod location_record;
pub mod ports;
pub mod render;
pub mod services;
pub mod watch;

#[cfg(kani)]
mod kani_proofs;

pub use battery::*;
pub use config::*;
pub use location::*;
pub use ports::*;
pub use render::*;
pub use services::*;
pub use watch::*;

use std::fmt;

#[derive(Debug)]
pub enum PhonekitError {
    Probe(String),
    Sync(String),
    Io(String),
}

impl fmt::Display for PhonekitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PhonekitError::Probe(msg) => write!(f, "battery probe failed: {msg}"),
            PhonekitError::Sync(msg) => write!(f, "photo sync failed: {msg}"),
            PhonekitError::Io(msg) => write!(f, "io failed: {msg}"),
        }
    }
}

impl std::error::Error for PhonekitError {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime};

    fn t(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    fn snap(entries: &[(&str, u64)]) -> Snapshot {
        entries
            .iter()
            .map(|(p, size)| {
                (
                    PathBuf::from(p),
                    (*size, SystemTime::UNIX_EPOCH + Duration::from_secs(1)),
                )
            })
            .collect()
    }

    fn reading(percentage: u8, status: ChargeStatus) -> BatteryReading {
        BatteryReading {
            percentage,
            status,
            health: BatteryHealth::Good,
        }
    }

    fn loc(lat: f64, lon: f64, tst: Option<u64>) -> LocationFix {
        LocationFix {
            lat,
            lon,
            time: String::new(),
            tst_epoch: tst,
            speed_mps: None,
            course_deg: None,
        }
    }

    fn moving(lat: f64, lon: f64, tst: u64, speed: f64, course: f64) -> LocationFix {
        LocationFix {
            lat,
            lon,
            time: String::new(),
            tst_epoch: Some(tst),
            speed_mps: Some(speed),
            course_deg: Some(course),
        }
    }

    // -- watch ----------------------------------------------------------

    #[test]
    fn prime_then_no_change_emits_nothing() {
        let mut state = WatchState::new(Duration::from_secs(60));
        state.prime(snap(&[("a.jpg", 10)]));
        assert!(state.observe(snap(&[("a.jpg", 10)]), t(1000)).is_empty());
    }

    #[test]
    fn new_file_emits_after_quiet_period() {
        let mut state = WatchState::new(Duration::from_secs(60));
        state.prime(snap(&[("a.jpg", 10)]));
        let with_new = snap(&[("a.jpg", 10), ("b.jpg", 20)]);
        assert!(state.observe(with_new.clone(), t(100)).is_empty());
        assert!(state.observe(with_new.clone(), t(130)).is_empty());
        let changed = state.observe(with_new, t(161));
        assert_eq!(changed, vec![PathBuf::from("b.jpg")]);
    }

    #[test]
    fn changing_snapshot_restarts_quiet_window() {
        let mut state = WatchState::new(Duration::from_secs(60));
        state.prime(snap(&[("a.jpg", 10)]));
        let growing = snap(&[("a.jpg", 10), ("b.jpg", 20)]);
        assert!(state.observe(growing.clone(), t(100)).is_empty());
        let grown_more = snap(&[("a.jpg", 10), ("b.jpg", 21)]);
        assert!(state.observe(grown_more.clone(), t(150)).is_empty());
        assert!(state.observe(grown_more.clone(), t(190)).is_empty());
        let changed = state.observe(grown_more, t(211));
        assert_eq!(changed, vec![PathBuf::from("b.jpg")]);
    }

    struct FakeProbe;

    impl BatteryProbe for FakeProbe {
        fn read(&self) -> Result<BatteryReading, PhonekitError> {
            Ok(reading(41, ChargeStatus::Discharging))
        }
    }

    #[test]
    fn battery_line_uses_probe() {
        let line = battery_line(&FakeProbe, "ts").expect("FakeProbe::read always returns Ok");
        assert_eq!(line, "ts level=41% status=Discharging health=Good");
    }

    struct FakeSync {
        calls: RefCell<Vec<Vec<PathBuf>>>,
    }

    impl PhotoSync for FakeSync {
        fn sync(&self, _root: &Path, files: &[PathBuf]) -> Result<(), PhonekitError> {
            self.calls.borrow_mut().push(files.to_vec());
            Ok(())
        }
    }

    #[test]
    fn run_once_syncs_only_after_quiet_period() {
        let mut state = WatchState::new(Duration::from_secs(60));
        state.prime(snap(&[("a.jpg", 10)]));
        let fake = FakeSync {
            calls: RefCell::new(Vec::new()),
        };
        let root = Path::new("/");
        let with_new = snap(&[("a.jpg", 10), ("b.jpg", 20)]);
        run_once(&mut state, &fake, root, with_new.clone(), t(100))
            .expect("FakeSync::sync always returns Ok");
        run_once(&mut state, &fake, root, with_new.clone(), t(200))
            .expect("FakeSync::sync always returns Ok");
        assert_eq!(fake.calls.borrow().len(), 1);
        assert_eq!(fake.calls.borrow()[0], vec![PathBuf::from("b.jpg")]);
    }

    // -- battery --------------------------------------------------------

    #[test]
    fn format_battery_line_is_stable() {
        assert_eq!(
            format_battery_line(
                &reading(82, ChargeStatus::Charging),
                "2026-12-11T14:00:00+0000"
            ),
            "2026-12-11T14:00:00+0000 level=82% status=Charging health=Good"
        );
    }

    #[test]
    fn render_battery_json_shape() {
        assert_eq!(
            render_battery_json(&reading(44, ChargeStatus::Discharging)),
            "{\"percentage\":44,\"status\":\"Discharging\",\"health\":\"Good\"}"
        );
    }

    #[test]
    fn battery_alert_low_battery_crossing() {
        assert_eq!(
            battery_alert(
                &reading(25, ChargeStatus::Discharging),
                &reading(19, ChargeStatus::Discharging)
            ),
            Some("low-battery")
        );
    }

    #[test]
    fn battery_alert_already_low_is_none() {
        assert_eq!(
            battery_alert(
                &reading(19, ChargeStatus::Discharging),
                &reading(10, ChargeStatus::Discharging)
            ),
            None
        );
    }

    #[test]
    fn battery_alert_charged_full() {
        assert_eq!(
            battery_alert(
                &reading(99, ChargeStatus::Charging),
                &reading(100, ChargeStatus::Full)
            ),
            Some("charged-full")
        );
    }

    #[test]
    fn battery_alert_still_full_is_none() {
        assert_eq!(
            battery_alert(
                &reading(100, ChargeStatus::Full),
                &reading(100, ChargeStatus::Full)
            ),
            None
        );
    }

    #[test]
    fn duty_poll_secs_low_discharge_is_120() {
        assert_eq!(
            duty_poll_secs(Some(&reading(10, ChargeStatus::Discharging))),
            120
        );
    }

    #[test]
    fn duty_skip_logs_low_discharge() {
        assert!(duty_skip_logs(&reading(10, ChargeStatus::Discharging)));
    }

    #[test]
    fn parse_battery_levels_extracts_percentages() {
        assert_eq!(
            parse_battery_levels("x level=44% y\nlevel=88%"),
            vec![44, 88]
        );
    }

    #[test]
    fn render_battery_sparkline_points() {
        let svg = render_battery_sparkline(&[0, 50, 100], 100, 40);
        assert!(svg.contains("0,40 50,20 100,0"));
    }

    // -- render ---------------------------------------------------------

    #[test]
    fn format_uptime_under_a_minute_is_minutes() {
        assert_eq!(format_uptime(0), "0m");
    }

    #[test]
    fn format_uptime_hours_and_minutes() {
        assert_eq!(format_uptime(3661), "1h 1m");
    }

    #[test]
    fn format_uptime_days_hours_minutes() {
        assert_eq!(format_uptime(90_061), "1d 1h 1m");
    }

    #[test]
    fn render_gallery_html_links_thumb_and_img() {
        let html = render_gallery_html(&["Camera/a b.jpg".to_string()]);
        assert!(html.contains("/thumb/Camera/a%20b.jpg"));
        assert!(html.contains("/img/Camera/a%20b.jpg"));
    }

    #[test]
    fn format_bwtest_line_mbps() {
        assert_eq!(
            format_bwtest_line("ts", 5_000_000, 2.5),
            "ts bytes=5000000 secs=2.50 mbps=2.00"
        );
    }

    #[test]
    fn format_bwtest_line_zero_elapsed() {
        assert_eq!(
            format_bwtest_line("ts", 100, 0.0),
            "ts bytes=100 secs=0.00 mbps=0.00"
        );
    }

    #[test]
    fn format_netinfo_line_no_addrs() {
        assert_eq!(format_netinfo_line("ts", &[]), "ts addrs=none");
    }

    #[test]
    fn format_netinfo_line_with_addr() {
        assert_eq!(
            format_netinfo_line("ts", &[("wlan0".to_string(), "192.168.1.5".to_string())]),
            "ts addrs=wlan0:192.168.1.5"
        );
    }

    #[test]
    fn format_storage_report_sorts_and_totals() {
        let rows = vec![
            ("DCIM".to_string(), 20480),
            ("Download".to_string(), 102400),
        ];
        assert_eq!(
            format_storage_report(&rows),
            "storage report\nDownload\t100 MiB\nDCIM\t20 MiB\nTOTAL\t120 MiB"
        );
    }

    #[test]
    fn format_age_cases() {
        assert_eq!(format_age(30), "30s ago");
        assert_eq!(format_age(300), "5m ago");
        assert_eq!(format_age(7200), "2h ago");
    }

    #[test]
    fn parse_uptime_output_cases() {
        assert_eq!(
            parse_uptime_output(" 14:35:04 up 21:12,  load average: 9.89"),
            21 * 3600 + 12 * 60
        );
        assert_eq!(
            parse_uptime_output(" 09:00:00 up 2 days,  3:04,  load average: 1"),
            2 * 86_400 + 3 * 3600 + 4 * 60
        );
        assert_eq!(
            parse_uptime_output(" 09:00:00 up 5 min,  load average: 1"),
            300
        );
        assert_eq!(parse_uptime_output("no uptime here"), 0);
    }

    #[test]
    fn md_notes_filters_and_sorts() {
        let paths = vec![
            "b.md".to_string(),
            "a.txt".to_string(),
            "a.md".to_string(),
            "sub/c.md".to_string(),
        ];
        assert_eq!(md_notes(&paths), vec!["a.md", "b.md", "sub/c.md"]);
    }

    #[test]
    fn index_line_format() {
        let info = ExifInfo {
            datetime_original: Some("2026:12:11 10:00:00".to_string()),
            width: Some(4000),
            height: Some(3000),
        };
        assert_eq!(
            format_index_line("Camera/a.jpg", 123, &info),
            "{\"path\":\"Camera/a.jpg\",\"size\":123,\"datetime_original\":\"2026:12:11 10:00:00\",\"width\":4000,\"height\":3000}"
        );
        assert_eq!(
            format_index_line("b.jpg", 0, &ExifInfo::empty()),
            "{\"path\":\"b.jpg\",\"size\":0,\"datetime_original\":null,\"width\":null,\"height\":null}"
        );
    }

    // -- location -------------------------------------------------------

    fn two_point_gpx() -> &'static str {
        "<gpx><trk><trkseg>\
            <trkpt lat=\"1.5\" lon=\"2.5\"><time>2026-01-01T00:00:00Z</time></trkpt>\
            <trkpt lat=\"51.5074\" lon=\"-0.1278\"><time>2026-12-12T00:00:00Z</time></trkpt>\
            </trkseg></trk></gpx>"
    }

    #[test]
    fn gpx_last_point_wins() {
        let fix = parse_last_gpx_point(two_point_gpx()).expect("two well-formed trkpt points");
        assert_eq!(fix.lat, 51.5074);
        assert_eq!(fix.lon, -0.1278);
        assert_eq!(fix.time, "2026-12-12T00:00:00Z");
    }

    #[test]
    fn gpx_last_point_renders_json() {
        let fix = parse_last_gpx_point(two_point_gpx()).expect("two well-formed trkpt points");
        assert!(render_location_json(&fix).contains("\"lat\":51.5074"));
    }

    #[test]
    fn gpx_without_trkpt_is_none() {
        assert!(parse_last_gpx_point("<gpx></gpx>").is_none());
    }

    #[test]
    fn gpx_time_yields_epoch() {
        // GPX time now yields an epoch, so age/newest-source logic can
        // compare GPX fixes against OwnTracks tst values.
        let fix = parse_last_gpx_point(two_point_gpx()).expect("two well-formed trkpt points");
        assert_eq!(fix.tst_epoch, Some(1_797_033_600));
    }

    #[test]
    fn iso8601_epoch_z_offset_fractional_and_invalid() {
        assert_eq!(parse_iso8601_epoch("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_iso8601_epoch("2026-12-12T00:00:00Z"),
            Some(1_797_033_600)
        );
        // The frozen OwnTracks tst from the 2026-12-12 stale-GPS incident.
        assert_eq!(
            parse_iso8601_epoch("2026-12-12T07:46:13Z"),
            Some(1_797_061_573)
        );
        assert_eq!(
            parse_iso8601_epoch("2026-12-12T02:46:13-05:00"),
            Some(1_797_061_573)
        );
        assert_eq!(
            parse_iso8601_epoch("2026-12-12T07:46:13.123Z"),
            Some(1_797_061_573)
        );
        assert_eq!(parse_iso8601_epoch("2026-13-12T00:00:00Z"), None);
        assert_eq!(parse_iso8601_epoch("2026-12-12T25:00:00Z"), None);
        assert_eq!(parse_iso8601_epoch("not-a-date"), None);
        assert_eq!(parse_iso8601_epoch(""), None);
    }

    #[test]
    fn termux_location_canonical_payload() {
        let fix = parse_termux_location(
            "{\"latitude\":34.4995,\"longitude\":-79.3095,\"altitude\":100.0,\
             \"accuracy\":65.0,\"bearing\":90.0,\"speed\":12.5,\"provider\":\"network\",\
             \"time\":1797061573000}",
        )
        .expect("canonical payload");
        assert_eq!(fix.lat, 34.4995);
        assert_eq!(fix.lon, -79.3095);
        assert_eq!(fix.tst_epoch, Some(1_797_061_573));
        assert_eq!(fix.speed_mps, Some(12.5));
        assert_eq!(fix.course_deg, Some(90.0));
    }

    #[test]
    fn termux_location_short_aliases_epoch_seconds() {
        let fix = parse_termux_location("{\"lat\":1.5,\"lon\":2.5,\"time\":1797061573}")
            .expect("alias payload");
        assert_eq!((fix.lat, fix.lon), (1.5, 2.5));
        assert_eq!(fix.tst_epoch, Some(1_797_061_573));
    }

    #[test]
    fn termux_location_iso_string_time() {
        let fix = parse_termux_location(
            "{\"latitude\":1.5,\"longitude\":2.5,\"time\":\"2026-12-12T07:46:13Z\"}",
        )
        .expect("iso payload");
        assert_eq!(fix.tst_epoch, Some(1_797_061_573));
    }

    #[test]
    fn termux_location_rejects_garbage_and_out_of_range() {
        assert_eq!(parse_termux_location(""), None);
        assert_eq!(parse_termux_location("not json at all"), None);
        assert_eq!(
            parse_termux_location("{\"latitude\":999.0,\"longitude\":2.5}"),
            None
        );
        assert_eq!(
            parse_termux_location("Termux:API is not yet available on Google Play"),
            None
        );
    }

    #[test]
    fn newest_fix_prefers_newer_epoch_and_live_on_tie() {
        // Fresher GPX beats stale replayed OwnTracks fix.
        let picked = newest_fix(
            Some(loc(1.0, 0.0, Some(100))),
            Some(loc(2.0, 0.0, Some(200))),
        );
        assert_eq!(picked.map(|f| f.lat), Some(2.0));
        // Newer OwnTracks beats older GPX.
        let picked = newest_fix(
            Some(loc(1.0, 0.0, Some(300))),
            Some(loc(2.0, 0.0, Some(200))),
        );
        assert_eq!(picked.map(|f| f.lat), Some(1.0));
        // Tie: live source wins.
        let picked = newest_fix(
            Some(loc(1.0, 0.0, Some(200))),
            Some(loc(2.0, 0.0, Some(200))),
        );
        assert_eq!(picked.map(|f| f.lat), Some(1.0));
        // Timestamped beats untimestamped, whichever side it is on.
        let picked = newest_fix(Some(loc(1.0, 0.0, None)), Some(loc(2.0, 0.0, Some(1))));
        assert_eq!(picked.map(|f| f.lat), Some(2.0));
        assert_eq!(newest_fix(None, None), None);
        assert_eq!(
            newest_fix(Some(loc(1.0, 0.0, Some(1))), None).map(|f| f.lat),
            Some(1.0)
        );
        assert_eq!(
            newest_fix(None, Some(loc(2.0, 0.0, Some(1)))).map(|f| f.lat),
            Some(2.0)
        );
    }

    #[test]
    fn stale_fix_replay_and_older_are_stale_newer_is_not() {
        // Identical replay (the stale-GPS incident: same tst republished
        // every 2 minutes) and out-of-order older fixes are stale.
        assert!(is_stale_fix(Some(1_797_061_573), Some(1_797_061_573)));
        assert!(is_stale_fix(Some(1_797_061_573), Some(1_797_000_000)));
        assert!(!is_stale_fix(Some(1_797_061_573), Some(1_797_061_574)));
        // Nothing to compare -> never stale.
        assert!(!is_stale_fix(None, Some(1)));
        assert!(!is_stale_fix(Some(1), None));
        assert!(!is_stale_fix(None, None));
    }

    #[test]
    fn trip_miles_sums_leg() {
        let fixes = vec![loc(0.0, 0.0, Some(0)), loc(0.0, 1.0, Some(100))];
        let (today, total) = trip_miles(&fixes, 200);
        assert!((today - 69.09).abs() < 0.1);
        assert!((total - 69.09).abs() < 0.1);
    }

    #[test]
    fn driving_label_fresh_fast_fix() {
        assert_eq!(
            driving_label(&moving(0.0, 0.0, 0, 27.0, 90.0), Some(30)).as_deref(),
            Some("Driving 60 mph E")
        );
    }

    #[test]
    fn driving_label_stale_fix_is_none() {
        assert_eq!(
            driving_label(&moving(0.0, 0.0, 0, 27.0, 90.0), Some(300)),
            None
        );
    }

    #[test]
    fn checkin_filename_has_no_colons() {
        assert!(
            checkin_filename("2026-12-12T02:00:00-0500")
                .chars()
                .all(|c| c != ':')
        );
    }

    #[test]
    fn render_checkin_md_includes_location() {
        let md = render_checkin_md("ts", "hello stop", Some(&loc(1.5, 2.5, None)));
        assert!(md.contains("Location: 1.5, 2.5"));
    }

    #[test]
    fn is_duplicate_fix_within_100ft() {
        assert!(is_duplicate_fix(
            &loc(0.0, 0.0, None),
            &loc(0.0, 0.00001, None)
        ));
    }

    #[test]
    fn is_duplicate_fix_beyond_100ft() {
        assert!(!is_duplicate_fix(
            &loc(0.0, 0.0, None),
            &loc(0.0, 0.001, None)
        ));
    }

    #[test]
    fn geofence_transition_arrived() {
        assert_eq!(
            geofence_transition(
                &loc(35.0, -79.3, None),
                &loc(34.49, -79.31, None),
                34.49,
                -79.31,
                1000
            ),
            Some("geofence-arrived")
        );
    }

    #[test]
    fn geofence_transition_left() {
        assert_eq!(
            geofence_transition(
                &loc(34.49, -79.31, None),
                &loc(35.0, -79.3, None),
                34.49,
                -79.31,
                1000
            ),
            Some("geofence-left")
        );
    }

    #[test]
    fn geofence_transition_inside_is_none() {
        assert_eq!(
            geofence_transition(
                &loc(34.49, -79.31, None),
                &loc(34.491, -79.31, None),
                34.49,
                -79.31,
                1000
            ),
            None
        );
    }

    #[test]
    fn map_tile_center_at_zoom_14() {
        assert_eq!(map_tile(0.0, 0.0, 14), (8192, 8192, 0.0, 0.0));
    }

    #[test]
    fn valid_tile_bounds() {
        assert!(valid_tile(15, 9165, 13033));
        assert!(valid_tile(0, 0, 0));
        assert!(!valid_tile(15, 32768, 0));
        assert!(!valid_tile(20, 0, 0));
    }

    #[test]
    fn render_map_html_links_local_tiles_not_provider() {
        let html = render_map_html(&loc(34.4995, -79.3095, None));
        assert!(html.contains("/tile/15/"));
        assert!(!html.contains("tile.openstreetmap.org"));
    }

    #[test]
    fn render_map_html_has_marker_and_links() {
        let html = render_map_html(&loc(34.4995, -79.3095, None));
        assert!(html.contains("class=\"marker\""));
        assert!(html.contains("OpenStreetMap"));
        assert!(html.contains("href=\"/map\""));
    }

    #[test]
    fn interactive_map_page() {
        let page = render_interactive_map_html(Some(&loc(34.4995, -79.3095, None)));
        assert!(page.contains("id=\"map\""));
        assert!(page.contains("/tile/"));
        assert!(page.contains("pointerdown"));
        assert!(page.contains("34.4995"));
        assert!(page.contains("Recenter on phone"));
    }

    #[test]
    fn newer_than_filters_by_mtime() {
        let mut snap = snap(&[("old.jpg", 10), ("new.jpg", 20)]);
        // snap() stamps all entries at t(1); restamp new.jpg to t(20).
        snap.insert(
            PathBuf::from("new.jpg"),
            (20, SystemTime::UNIX_EPOCH + Duration::from_secs(20)),
        );
        let got = newer_than(&snap, t(15));
        assert_eq!(got, vec![PathBuf::from("new.jpg")]);
        assert!(newer_than(&snap, t(25)).is_empty());
    }

    // -- config ---------------------------------------------------------

    #[test]
    fn device_name_config_parsing() {
        assert_eq!(
            parse_config("# comment\ndevice_name=Joseph's Galaxy S25\nother=x\n").device_name,
            Some("Joseph's Galaxy S25".to_string())
        );
        assert_eq!(parse_config("device_name=\n").device_name, None);
        assert_eq!(parse_config("other=x\n").device_name, None);
    }

    #[test]
    fn legacy_config_parses_scalar_fields() {
        let cfg = parse_config(
            "device_name=Bob's Phone\nwatch_quiet_secs=30\npage_refresh_secs=45\ntile_fetch_enabled=off\n",
        );
        assert_eq!(cfg.device_name.as_deref(), Some("Bob's Phone"));
        assert_eq!(cfg.watch_quiet_secs, Some(30));
        assert_eq!(cfg.page_refresh_secs, Some(45));
        assert!(!cfg.tile_fetch_enabled);
    }

    #[test]
    fn legacy_config_parses_mac_fields() {
        let mac_cfg = parse_config(
            "mac_host=u@1.2.3.4\nmac_key=/keys/id\nmac_backup_dir=/tmp/bk\nserve_addr=127.0.0.1:9000\n",
        );
        assert_eq!(mac_cfg.mac_host.as_deref(), Some("u@1.2.3.4"));
        assert_eq!(mac_cfg.mac_key.as_deref(), Some("/keys/id"));
        assert_eq!(mac_cfg.mac_backup_dir.as_deref(), Some("/tmp/bk"));
        assert_eq!(mac_cfg.serve_addr.as_deref(), Some("127.0.0.1:9000"));
    }

    #[test]
    fn valid_quiet_secs_clamps() {
        assert_eq!(valid_quiet_secs(0), 5);
        assert_eq!(valid_quiet_secs(99999), 3600);
        assert_eq!(valid_quiet_secs(60), 60);
    }

    #[test]
    fn url_decode_handles_plus_and_percent() {
        assert_eq!(url_decode("a+b%26c%20d"), "a b&c d");
    }

    #[test]
    fn parse_form_preserves_pairs() {
        assert_eq!(
            parse_form("device_name=A+B&watch_quiet_secs=45"),
            vec![
                ("device_name".to_string(), "A B".to_string()),
                ("watch_quiet_secs".to_string(), "45".to_string()),
            ]
        );
    }

    #[test]
    fn render_settings_html_marks_saved() {
        let cfg = parse_config("device_name=Bob's Phone\n");
        let html = render_settings_html(&cfg, true);
        assert!(html.contains("Saved ✓"));
        assert!(html.contains("value=\"Bob&#39;s Phone\"") || html.contains("Bob's Phone"));
    }

    // -- dedupe / rename ------------------------------------------------

    fn dup_map() -> HashMap<String, Vec<String>> {
        HashMap::from([
            (
                "aaaabbbbcccc".to_string(),
                vec!["x.jpg".to_string(), "y.jpg".to_string()],
            ),
            ("unique".to_string(), vec!["z.jpg".to_string()]),
        ])
    }

    #[test]
    fn dedupe_groups_drops_unique_hashes() {
        assert_eq!(dedupe_groups(&dup_map()).len(), 1);
    }

    #[test]
    fn format_dedupe_report_lists_groups() {
        let report = format_dedupe_report(&dedupe_groups(&dup_map()));
        assert!(report.starts_with("1 duplicate group(s)"));
        assert!(report.contains("x.jpg"));
    }

    #[test]
    fn format_dedupe_report_empty() {
        assert_eq!(format_dedupe_report(&[]), "no duplicates found");
    }

    #[test]
    fn rename_target_first_uses_base_name() {
        let mut taken = std::collections::HashSet::new();
        assert_eq!(
            rename_target("2025:07:23 12:44:25", "JPG", &mut taken),
            "20250723_124425.jpg"
        );
    }

    #[test]
    fn rename_target_second_call_gets_suffix() {
        let mut taken = std::collections::HashSet::new();
        let _ = rename_target("2025:07:23 12:44:25", "JPG", &mut taken);
        assert_eq!(
            rename_target("2025:07:23 12:44:25", "jpg", &mut taken),
            "20250723_124425_2.jpg"
        );
    }

    #[test]
    fn quarantine_candidates_keeps_shortest_path() {
        let groups = vec![(
            "h".to_string(),
            vec![
                "DCIM/Camera/b.jpg".to_string(),
                "DCIM/Camera/a.jpg".to_string(),
            ],
        )];
        assert_eq!(
            quarantine_candidates(&groups),
            vec!["DCIM/Camera/b.jpg".to_string()]
        );
    }

    // -- status ---------------------------------------------------------

    fn status_fixture() -> StatusReport {
        StatusReport {
            battery: Some(reading(44, ChargeStatus::Discharging)),
            disk_use_pct: Some(80),
            uptime_secs: 3661,
            generated_at: "ts".to_string(),
            services: vec![ServiceState {
                name: "sshd".to_string(),
                running: true,
            }],
            syncthing: Some(SyncthingState {
                local_files: 270,
                global_files: 273,
                need_files: 3,
            }),
            thumb_cache_files: 273,
            tile_packs: vec!["test.mbtiles".to_string()],
            today_miles: 12.3,
            total_miles: 45.6,
            driving_label: Some("Driving 60 mph E".to_string()),
            audit_tail: vec!["2026-01-01 settings saved".to_string()],
            battery_levels: vec![44, 88],
            device_name: "josephs-s25".to_string(),
            location: Some(LocationFix {
                lat: 34.49,
                lon: -79.31,
                time: "1797000000".to_string(),
                tst_epoch: Some(1797000000),
                speed_mps: Some(27.0),
                course_deg: Some(90.0),
            }),
            location_age_secs: Some(300),
            notes: vec!["README.md".to_string()],
            battery_tail: vec![],
            page_refresh_secs: Some(30),
        }
    }

    #[test]
    fn render_status_json_fields() {
        let json = render_status_json(&status_fixture());
        assert!(json.contains("\"thumb_cache_files\":273"));
        assert!(json.contains("\"tile_packs\":[\"test.mbtiles\"]"));
        assert!(json.contains("\"today_miles\":12.3"));
        assert!(json.contains("\"battery_levels\":[44,88]"));
        assert!(json.contains("\"device_name\":\"josephs-s25\""));
        assert!(json.contains("\"location_age_secs\":300"));
        assert!(json.contains("\"running\":true"));
    }

    #[test]
    fn render_status_text_summary() {
        let text = render_status_text(&status_fixture());
        assert!(text.contains("service sshd: up"));
        assert!(text.contains("syncthing DCIM: 270/273, 3 needed"));
        assert!(text.contains("driven today: 12.3 mi"));
        assert!(text.contains("Driving 60 mph E"));
    }

    #[test]
    fn status_html_includes_refresh_and_favicon() {
        let html = render_status_html(&status_fixture());
        assert!(html.contains("<meta http-equiv=\"refresh\" content=\"30\">"));
        assert!(html.contains("rel=\"icon\""));
    }

    #[test]
    fn status_html_no_refresh_when_unset() {
        let report = StatusReport {
            page_refresh_secs: None,
            ..status_fixture()
        };
        assert!(!render_status_html(&report).contains("http-equiv=\"refresh\""));
    }

    #[test]
    fn status_html_escapes_note_names() {
        let report = StatusReport {
            notes: vec!["<script>.md".to_string()],
            ..status_fixture()
        };
        let html = render_status_html(&report);
        assert!(html.contains("&lt;script&gt;.md"));
        assert!(!html.contains("<script>.md"));
        assert!(html.contains("44%"));
        assert!(html.contains("<title>josephs-s25 status</title>"));
    }
}
