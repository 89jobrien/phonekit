//! Application services: use-case orchestration over the ports.
//!
//! Each service is generic over the port it consumes (max one generic
//! parameter per item, matching `WatchState`/`run_once`) and returns a
//! decision; the driver/adapters perform the effects.

pub mod dotfiles;
pub mod status;

pub use dotfiles::{
    BootstrapState, BootstrapStep, FileEntry, FileState, RepoSpec, format_bootstrap_step,
    plan_bootstrap, review_gate_lines, summarize_drift,
};
pub use status::{ServiceState, StatusReport, StatusSnapshot, SyncthingState, assemble_status};

use crate::{
    BatteryProbe, BatteryReading, ExifExtractor, LocationFix, LocationHistory, PhonekitConfig,
    PhonekitError, Snapshot, battery_alert, duty_skip_logs, format_index_line, geofence_transition,
    is_duplicate_fix, is_image_path, valid_geofence, valid_quiet_secs, valid_refresh_secs,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Planned renames plus the images skipped for missing EXIF dates.
#[derive(Debug, Clone, PartialEq)]
pub struct RenamePlan {
    pub renames: Vec<(PathBuf, PathBuf)>,
    pub skipped_no_exif: usize,
}

/// One watch-loop battery sample: reading plus the duty decisions.
#[derive(Debug, Clone, PartialEq)]
pub struct BatteryPoll {
    pub reading: BatteryReading,
    pub alert: Option<&'static str>,
    pub skip_logs: bool,
}

/// One geofence alert decision; the adapter writes the alert file and
/// audit line.
#[derive(Debug, Clone, PartialEq)]
pub struct AlertEvent {
    pub kind: &'static str,
    pub detail: String,
}

/// Result of ingesting one OwnTracks fix.
#[derive(Debug, Clone, PartialEq)]
pub struct IngestOutcome {
    /// True when the fix was appended to history (not a near-duplicate).
    pub recorded: bool,
    pub alerts: Vec<AlertEvent>,
}

/// DCIM-only quarantine policy: keep one keeper per hash inside the
/// DCIM prefix (shortest path wins, see `quarantine_candidates`) and
/// return everything else.
pub fn dedupe_quarantine_candidates(
    groups: &[(String, Vec<String>)],
    dcim_prefix: &str,
) -> Vec<String> {
    let dcim_groups: Vec<(String, Vec<String>)> = groups
        .iter()
        .map(|(hash, paths)| {
            (
                hash.clone(),
                paths
                    .iter()
                    .filter(|p| p.starts_with(dcim_prefix))
                    .cloned()
                    .collect::<Vec<String>>(),
            )
        })
        .filter(|(_, paths)| paths.len() > 1)
        .collect();
    quarantine_candidates(&dcim_groups)
}

/// Taken-names construction and collision planning for DCIM images.
/// Applying the plan is an infra effect.
pub fn plan_renames<E: ExifExtractor>(snap: &Snapshot, dcim: &Path, exif: &E) -> RenamePlan {
    let mut paths: Vec<&PathBuf> = snap.keys().filter(|p| is_image_path(p)).collect();
    paths.sort();
    let mut taken: HashMap<PathBuf, HashSet<String>> = HashMap::new();
    for path in snap.keys() {
        if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
            taken
                .entry(parent.to_path_buf())
                .or_default()
                .insert(name.to_string_lossy().to_string());
        }
    }
    let mut renames = Vec::new();
    let mut skipped_no_exif = 0;
    for path in paths {
        let info = exif.extract(path);
        let Some(datetime) = &info.datetime_original else {
            skipped_no_exif += 1;
            continue;
        };
        let parent = path.parent().unwrap_or(dcim).to_path_buf();
        let current = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_string();
        let dir_taken = taken.entry(parent.clone()).or_default();
        dir_taken.remove(&current);
        let target = rename_target(datetime, &ext, dir_taken);
        if target == current {
            continue;
        }
        renames.push((path.to_path_buf(), parent.join(target)));
    }
    RenamePlan {
        renames,
        skipped_no_exif,
    }
}

/// Formats photo-index.jsonl lines for the image entries among
/// `(path, size)` pairs; non-images are skipped.
pub fn format_index_entries<E: ExifExtractor>(
    dcim: &Path,
    entries: &[(PathBuf, u64)],
    exif: &E,
) -> Vec<String> {
    entries
        .iter()
        .filter(|(path, _)| is_image_path(path))
        .map(|(path, size)| {
            let info = exif.extract(path);
            let rel = path
                .strip_prefix(dcim)
                .unwrap_or(path)
                .display()
                .to_string();
            format_index_line(&rel, *size, &info)
        })
        .collect()
}

/// One watch-loop battery step: read the probe, then decide the alert
/// (threshold crossing vs `prev`) and whether hourly logs are skipped.
pub fn battery_poll<P: BatteryProbe>(
    probe: &P,
    prev: Option<&BatteryReading>,
) -> Result<BatteryPoll, PhonekitError> {
    let reading = probe.read()?;
    let alert = prev.and_then(|p| battery_alert(p, &reading));
    let skip_logs = duty_skip_logs(&reading);
    Ok(BatteryPoll {
        reading,
        alert,
        skip_logs,
    })
}

/// Ingest one accepted OwnTracks fix: append to history unless it is a
/// stationary near-duplicate of the last stored fix, then report any
/// geofence transition. The adapter performs the alert/audit writes.
pub struct OwnTracksIngest<H: LocationHistory> {
    history: H,
}

impl<H: LocationHistory> OwnTracksIngest<H> {
    pub fn new(history: H) -> Self {
        OwnTracksIngest { history }
    }

    pub fn ingest(
        &self,
        fix: &LocationFix,
        cfg: &PhonekitConfig,
    ) -> Result<IngestOutcome, PhonekitError> {
        let prev = self.history.latest();
        let is_dupe = prev
            .as_ref()
            .map(|p| is_duplicate_fix(p, fix))
            .unwrap_or(false);
        if !is_dupe {
            self.history.append(fix)?;
        }
        let mut alerts = Vec::new();
        if let (Some(p), Some((center_lat, center_lon, radius_m))) =
            (prev.as_ref(), valid_geofence(cfg))
            && let Some(kind) = geofence_transition(p, fix, center_lat, center_lon, radius_m)
        {
            alerts.push(AlertEvent {
                kind,
                detail: format!("{},{}", fix.lat, fix.lon),
            });
        }
        Ok(IngestOutcome {
            recorded: !is_dupe,
            alerts,
        })
    }
}

/// Pure `/settings` POST rule: (current config, submitted form) -> new
/// config. Blank device_name unsets it; quiet seconds clamp; tile toggle;
/// geofence lat/lon only pair when both are in range (blank fields clear);
/// radius clamps to 50..=100_000.
pub fn apply_settings_form(cfg: &PhonekitConfig, fields: &[(String, String)]) -> PhonekitConfig {
    let mut cfg = cfg.clone();
    let get = |key: &str| {
        fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    };
    match get("device_name") {
        Some(v) if !v.trim().is_empty() => cfg.device_name = Some(v.trim().to_string()),
        Some(_) => cfg.device_name = None,
        None => {}
    }
    if let Some(q) = get("watch_quiet_secs").and_then(|v| v.trim().parse::<u64>().ok()) {
        cfg.watch_quiet_secs = Some(valid_quiet_secs(q));
    }
    if let Some(r) = get("page_refresh_secs").and_then(|v| v.trim().parse::<u64>().ok()) {
        cfg.page_refresh_secs = Some(valid_refresh_secs(r));
    } else if get("page_refresh_secs")
        .map(|v| v.trim().is_empty())
        .unwrap_or(false)
    {
        cfg.page_refresh_secs = None;
    }
    if let Some(v) = get("tile_fetch_enabled") {
        cfg.tile_fetch_enabled = v != "disabled";
    }
    let geo_num = |key: &str| get(key).and_then(|v| v.trim().parse::<f64>().ok());
    match (geo_num("geofence_lat"), geo_num("geofence_lon")) {
        (Some(lat), Some(lon))
            if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) =>
        {
            cfg.geofence_lat = Some(lat);
            cfg.geofence_lon = Some(lon);
        }
        _ => {
            if get("geofence_lat")
                .map(|v| v.trim().is_empty())
                .unwrap_or(false)
            {
                cfg.geofence_lat = None;
            }
            if get("geofence_lon")
                .map(|v| v.trim().is_empty())
                .unwrap_or(false)
            {
                cfg.geofence_lon = None;
            }
        }
    }
    match get("geofence_radius_m") {
        Some(v) if v.trim().is_empty() => cfg.geofence_radius_m = None,
        Some(v) => {
            if let Ok(n) = v.trim().parse::<u64>() {
                cfg.geofence_radius_m = Some(n.clamp(50, 100_000));
            }
        }
        None => {}
    }
    cfg
}

pub fn dedupe_groups(by_hash: &HashMap<String, Vec<String>>) -> Vec<(String, Vec<String>)> {
    let mut groups: Vec<(String, Vec<String>)> = by_hash
        .iter()
        .filter(|(_, paths)| paths.len() > 1)
        .map(|(h, p)| (h.clone(), p.clone()))
        .collect();
    groups.sort_by_key(|g| g.0.clone());
    groups
}
/// EXIF datetime ("2025:07:23 12:44:25") + extension -> collision-free
/// filename ("20250723_124425.jpg", then "_2", "_3", ...). Inserts the
/// chosen name into `taken`.
pub fn rename_target(
    datetime: &str,
    ext: &str,
    taken: &mut std::collections::HashSet<String>,
) -> String {
    let (date, time) = datetime.split_once(' ').unwrap_or((datetime, ""));
    let digits_of = |s: &str| -> String { s.chars().filter(|c| c.is_ascii_digit()).collect() };
    let d = digits_of(date);
    let t = digits_of(time);
    let base = if d.is_empty() && t.is_empty() {
        "undated".to_string()
    } else if t.is_empty() {
        d
    } else {
        format!("{d}_{t}")
    };
    let ext = ext.to_ascii_lowercase();
    let mut candidate = format!("{base}.{ext}");
    let mut n = 2;
    while taken.contains(&candidate) {
        candidate = format!("{base}_{n}.{ext}");
        n += 1;
    }
    taken.insert(candidate.clone());
    candidate
}

/// Keeper for each group is the shortest path (then lexicographic);
/// everything else is a quarantine candidate.
pub fn quarantine_candidates(groups: &[(String, Vec<String>)]) -> Vec<String> {
    let mut out = Vec::new();
    for (_, paths) in groups {
        let mut sorted = paths.clone();
        sorted.sort_by_key(|p| (p.len(), p.clone()));
        out.extend(sorted.into_iter().skip(1));
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BatteryHealth, ChargeStatus, ExifInfo};
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::time::SystemTime;

    struct FakeExif(HashMap<PathBuf, ExifInfo>);

    impl ExifExtractor for FakeExif {
        fn extract(&self, path: &Path) -> ExifInfo {
            self.0.get(path).cloned().unwrap_or_else(ExifInfo::empty)
        }
    }

    fn exif_at(path: &str, datetime: &str) -> (PathBuf, ExifInfo) {
        (
            PathBuf::from(path),
            ExifInfo {
                datetime_original: Some(datetime.to_string()),
                width: None,
                height: None,
            },
        )
    }

    fn snap(entries: &[(&str, u64)]) -> Snapshot {
        entries
            .iter()
            .map(|(p, size)| (PathBuf::from(p), (*size, SystemTime::UNIX_EPOCH)))
            .collect()
    }

    #[test]
    fn dedupe_quarantine_candidates_filters_to_dcim_and_keeps_shortest() {
        let groups = vec![
            (
                "h1".to_string(),
                vec![
                    "/storage/DCIM/sub/b.jpg".to_string(),
                    "/storage/DCIM/a.jpg".to_string(),
                    "/storage/Download/c.jpg".to_string(),
                ],
            ),
            (
                "h2".to_string(),
                vec![
                    "/storage/DCIM/x.jpg".to_string(),
                    "/storage/Download/y.jpg".to_string(),
                ],
            ),
        ];
        assert_eq!(
            dedupe_quarantine_candidates(&groups, "/storage/DCIM/"),
            vec!["/storage/DCIM/sub/b.jpg".to_string()]
        );
    }

    #[test]
    fn dedupe_quarantine_candidates_empty_when_no_dcim_duplicates() {
        let groups = vec![(
            "h1".to_string(),
            vec![
                "/storage/DCIM/a.jpg".to_string(),
                "/storage/Download/b.jpg".to_string(),
            ],
        )];
        assert!(dedupe_quarantine_candidates(&groups, "/storage/DCIM/").is_empty());
    }

    #[test]
    fn plan_renames_plans_collision_suffix_and_skips_no_exif() {
        let snap = snap(&[
            ("/dcim/IMG_1.jpg", 10),
            ("/dcim/IMG_2.jpg", 20),
            ("/dcim/IMG_3.jpg", 30),
            ("/dcim/notes.txt", 5),
        ]);
        let exif = FakeExif(
            [
                exif_at("/dcim/IMG_1.jpg", "2025:07:23 12:44:25"),
                exif_at("/dcim/IMG_2.jpg", "2025:07:23 12:44:25"),
            ]
            .into_iter()
            .collect(),
        );
        let plan = plan_renames(&snap, Path::new("/dcim"), &exif);
        assert_eq!(
            plan.renames,
            vec![
                (
                    PathBuf::from("/dcim/IMG_1.jpg"),
                    PathBuf::from("/dcim/20250723_124425.jpg")
                ),
                (
                    PathBuf::from("/dcim/IMG_2.jpg"),
                    PathBuf::from("/dcim/20250723_124425_2.jpg")
                ),
            ]
        );
        assert_eq!(plan.skipped_no_exif, 1);
    }

    #[test]
    fn plan_renames_no_rename_when_name_already_target() {
        let snap = snap(&[("/dcim/20250723_124425.jpg", 10)]);
        let exif = FakeExif(
            [exif_at("/dcim/20250723_124425.jpg", "2025:07:23 12:44:25")]
                .into_iter()
                .collect(),
        );
        let plan = plan_renames(&snap, Path::new("/dcim"), &exif);
        assert!(plan.renames.is_empty());
        assert_eq!(plan.skipped_no_exif, 0);
    }

    #[test]
    fn format_index_entries_skips_non_images() {
        let exif = FakeExif(
            [exif_at("/dcim/a.jpg", "2025:07:23 12:44:25")]
                .into_iter()
                .collect(),
        );
        let entries = vec![
            (PathBuf::from("/dcim/a.jpg"), 100),
            (PathBuf::from("/dcim/b.txt"), 50),
        ];
        let lines = format_index_entries(Path::new("/dcim"), &entries, &exif);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("\"path\":\"a.jpg\""));
        assert!(lines[0].contains("\"size\":100"));
        assert!(lines[0].contains("\"datetime_original\":\"2025:07:23 12:44:25\""));
    }

    struct FakeProbe(BatteryReading);

    impl BatteryProbe for FakeProbe {
        fn read(&self) -> Result<BatteryReading, PhonekitError> {
            Ok(self.0.clone())
        }
    }

    fn reading(percentage: u8, status: ChargeStatus) -> BatteryReading {
        BatteryReading {
            percentage,
            status,
            health: BatteryHealth::Good,
        }
    }

    #[test]
    fn battery_poll_reports_low_battery_alert_and_skip_logs() {
        let prev = reading(25, ChargeStatus::Discharging);
        let poll = battery_poll(
            &FakeProbe(reading(15, ChargeStatus::Discharging)),
            Some(&prev),
        )
        .expect("fake probe cannot fail");
        assert_eq!(poll.alert, Some("low-battery"));
        assert!(poll.skip_logs);
    }

    #[test]
    fn battery_poll_no_alert_without_previous_reading() {
        let poll = battery_poll(&FakeProbe(reading(15, ChargeStatus::Discharging)), None)
            .expect("fake probe cannot fail");
        assert_eq!(poll.alert, None);
        assert!(poll.skip_logs);
    }

    fn fix(lat: f64, lon: f64) -> LocationFix {
        LocationFix {
            lat,
            lon,
            time: String::new(),
            tst_epoch: None,
            speed_mps: None,
            course_deg: None,
        }
    }

    struct FakeHistory {
        fixes: std::cell::RefCell<Vec<LocationFix>>,
    }

    impl FakeHistory {
        fn new(fixes: Vec<LocationFix>) -> Self {
            FakeHistory {
                fixes: std::cell::RefCell::new(fixes),
            }
        }
    }

    impl LocationHistory for FakeHistory {
        fn latest(&self) -> Option<LocationFix> {
            self.fixes.borrow().last().cloned()
        }

        fn history(&self) -> Vec<LocationFix> {
            self.fixes.borrow().clone()
        }

        fn append(&self, fix: &LocationFix) -> Result<(), PhonekitError> {
            self.fixes.borrow_mut().push(fix.clone());
            Ok(())
        }
    }

    #[test]
    fn own_tracks_ingest_appends_new_fix_without_alerts() {
        let ingest = OwnTracksIngest::new(FakeHistory::new(vec![fix(34.0, -79.0)]));
        let outcome = ingest
            .ingest(&fix(34.01, -79.0), &PhonekitConfig::default())
            .expect("fake history cannot fail");
        assert!(outcome.recorded);
        assert!(outcome.alerts.is_empty());
    }

    #[test]
    fn own_tracks_ingest_skips_near_duplicate() {
        let ingest = OwnTracksIngest::new(FakeHistory::new(vec![fix(34.0, -79.0)]));
        let outcome = ingest
            .ingest(&fix(34.0, -79.0), &PhonekitConfig::default())
            .expect("fake history cannot fail");
        assert!(!outcome.recorded);
        assert!(outcome.alerts.is_empty());
    }

    fn geofence_cfg(lat: f64, lon: f64, radius_m: u64) -> PhonekitConfig {
        PhonekitConfig {
            geofence_lat: Some(lat),
            geofence_lon: Some(lon),
            geofence_radius_m: Some(radius_m),
            ..PhonekitConfig::default()
        }
    }

    #[test]
    fn own_tracks_ingest_reports_geofence_arrived() {
        let ingest = OwnTracksIngest::new(FakeHistory::new(vec![fix(34.0, -79.0)]));
        let outcome = ingest
            .ingest(&fix(34.5, -79.3), &geofence_cfg(34.5, -79.3, 500))
            .expect("fake history cannot fail");
        assert_eq!(outcome.alerts.len(), 1);
        assert_eq!(outcome.alerts[0].kind, "geofence-arrived");
        assert_eq!(outcome.alerts[0].detail, "34.5,-79.3");
    }

    #[test]
    fn own_tracks_ingest_reports_geofence_left() {
        let ingest = OwnTracksIngest::new(FakeHistory::new(vec![fix(34.5, -79.3)]));
        let outcome = ingest
            .ingest(&fix(34.0, -79.0), &geofence_cfg(34.5, -79.3, 500))
            .expect("fake history cannot fail");
        assert_eq!(outcome.alerts.len(), 1);
        assert_eq!(outcome.alerts[0].kind, "geofence-left");
        assert_eq!(outcome.alerts[0].detail, "34,-79");
    }

    fn fields(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn apply_settings_form_sets_and_clears_device_name() {
        let cfg = PhonekitConfig {
            device_name: Some("Old".to_string()),
            ..PhonekitConfig::default()
        };
        let set = apply_settings_form(&cfg, &fields(&[("device_name", " New Phone ")]));
        assert_eq!(set.device_name.as_deref(), Some("New Phone"));
        let cleared = apply_settings_form(&set, &fields(&[("device_name", "   ")]));
        assert_eq!(cleared.device_name, None);
    }

    #[test]
    fn apply_settings_form_clamps_quiet_secs() {
        let cfg = PhonekitConfig::default();
        assert_eq!(
            apply_settings_form(&cfg, &fields(&[("watch_quiet_secs", "1")])).watch_quiet_secs,
            Some(5)
        );
        assert_eq!(
            apply_settings_form(&cfg, &fields(&[("watch_quiet_secs", "99999")])).watch_quiet_secs,
            Some(3600)
        );
    }

    #[test]
    fn apply_settings_form_sets_and_clears_page_refresh() {
        let cfg = PhonekitConfig::default();
        assert_eq!(
            apply_settings_form(&cfg, &fields(&[("page_refresh_secs", "1")])).page_refresh_secs,
            Some(5)
        );
        let set = PhonekitConfig {
            page_refresh_secs: Some(30),
            ..PhonekitConfig::default()
        };
        assert_eq!(
            apply_settings_form(&set, &fields(&[("page_refresh_secs", "")])).page_refresh_secs,
            None
        );
    }

    #[test]
    fn apply_settings_form_toggles_tiles() {
        let cfg = PhonekitConfig::default();
        assert!(
            !apply_settings_form(&cfg, &fields(&[("tile_fetch_enabled", "disabled")]))
                .tile_fetch_enabled
        );
        assert!(
            apply_settings_form(&cfg, &fields(&[("tile_fetch_enabled", "enabled")]))
                .tile_fetch_enabled
        );
    }

    #[test]
    fn apply_settings_form_pairs_geofence_and_clamps_radius() {
        let cfg = PhonekitConfig::default();
        let updated = apply_settings_form(
            &cfg,
            &fields(&[
                ("geofence_lat", "34.5"),
                ("geofence_lon", "-79.3"),
                ("geofence_radius_m", "10"),
            ]),
        );
        assert_eq!(updated.geofence_lat, Some(34.5));
        assert_eq!(updated.geofence_lon, Some(-79.3));
        assert_eq!(updated.geofence_radius_m, Some(50));
        let wide = apply_settings_form(&cfg, &fields(&[("geofence_radius_m", "999999")]));
        assert_eq!(wide.geofence_radius_m, Some(100_000));
    }

    #[test]
    fn apply_settings_form_clears_blank_geofence_fields() {
        let cfg = geofence_cfg(34.5, -79.3, 500);
        let cleared =
            apply_settings_form(&cfg, &fields(&[("geofence_lat", ""), ("geofence_lon", "")]));
        assert_eq!(cleared.geofence_lat, None);
        assert_eq!(cleared.geofence_lon, None);
    }

    #[test]
    fn apply_settings_form_ignores_out_of_range_geofence() {
        let cfg = geofence_cfg(34.5, -79.3, 500);
        let unchanged = apply_settings_form(
            &cfg,
            &fields(&[("geofence_lat", "999"), ("geofence_lon", "0")]),
        );
        assert_eq!(unchanged.geofence_lat, Some(34.5));
        assert_eq!(unchanged.geofence_lon, Some(-79.3));
    }
}
