//! Application services: use-case orchestration over the ports.
//!
//! Each service is generic over the port it consumes (max one generic
//! parameter per item, matching `WatchState`/`run_once`) and returns a
//! decision; the driver/adapters perform the effects.
//!
//! TODO(solid/services): remaining extractions:
//!
//! 3. OwnTracksIngest — ingest rules currently inside the HTTP
//!    handler (phonekit-infra `handle_stream`, `/owntracks` arm):
//!    100 ft duplicate suppression (`is_duplicate_fix`), history
//!    append policy, geofence transition -> alert + audit emission.
//!    The HTTP adapter should only translate request/response.
//! 4. SettingsUpdate — form validation currently in the `/settings`
//!    POST arm of `handle_stream`: device_name blank-means-unset,
//!    watch_quiet_secs clamp (already `valid_quiet_secs`), tile
//!    toggle, geofence lat/lon pairing + radius clamp 50..=100_000.
//!    Pure rule: (current config, submitted form) -> new config.
//! 5. StatusAssembler — derivations currently in infra
//!    `gather_status`: location age from epoch, trip miles over
//!    history, driving label. Input becomes a raw StatusSnapshot
//!    from a StatusSource port (see ports stub); output is the
//!    existing `StatusReport`.

use crate::{
    battery_alert, duty_skip_logs, format_index_line, is_image_path, quarantine_candidates,
    rename_target, BatteryProbe, BatteryReading, ExifExtractor, PhonekitError, Snapshot,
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
}
