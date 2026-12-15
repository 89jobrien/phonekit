//! Location adapter: newest fix across sources, OwnTracks history.

use crate::*;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Latest fix across all location sources, if any: the live
/// OwnTracks post file, GPS Logger GPX exports in shared storage,
/// and direct Termux:API polls (`poll_termux_location`).
/// The newest by timestamp wins — previously the OwnTracks file won
/// unconditionally, so when OwnTracks froze on a cached fix (same tst
/// replayed every 2 minutes, 2026-12-12 incident) a fresher GPX
/// track could never surface.
pub fn latest_location() -> Option<phonekit_domain::LocationFix> {
    use std::io::{Read as _, Seek, SeekFrom};
    let owntracks = std::fs::read_to_string(home().join("owntracks-last.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|v| {
            let lat = v["lat"].as_f64()?;
            let lon = v["lon"].as_f64()?;
            let tst = v["tst"].as_u64();
            let time = tst.map(|t| t.to_string()).unwrap_or_default();
            Some(phonekit_domain::LocationFix {
                lat,
                lon,
                time,
                tst_epoch: tst,
                speed_mps: v["vel"].as_f64(),
                course_deg: v["cog"].as_f64(),
            })
        });
    let shared = home().join("storage").join("shared");
    let mut newest: Option<(SystemTime, PathBuf)> = None;
    for (path, (_, modified)) in [
        "GPSLogger",
        "BasicAirData",
        "GPSLoggerRecorder",
        "gpslogger",
        "Download",
    ]
    .iter()
    .flat_map(|d| scan(&shared.join(d)))
    {
        let is_gpx = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("gpx"))
            .unwrap_or(false);
        if is_gpx && newest.as_ref().map(|(t, _)| modified > *t).unwrap_or(true) {
            newest = Some((modified, path));
        }
    }
    let gpx = newest.and_then(|(_, file)| {
        let mut f = std::fs::File::open(&file).ok()?;
        let len = f.metadata().ok()?.len();
        f.seek(SeekFrom::Start(len.saturating_sub(65_536))).ok()?;
        let mut bytes = Vec::new();
        f.read_to_end(&mut bytes).ok()?;
        let tail = String::from_utf8_lossy(&bytes);
        phonekit_domain::parse_last_gpx_point(&tail)
    });
    // Third source: direct Termux:API polls by the watch loop
    // (~/termux-location-last.json). Folded last so a fresh poll wins
    // over both a replayed OwnTracks fix and an older GPX tail.
    let termux_fix = std::fs::read_to_string(home().join("termux-location-last.json"))
        .ok()
        .and_then(|text| phonekit_domain::parse_termux_location(&text));
    phonekit_domain::newest_fix(phonekit_domain::newest_fix(owntracks, gpx), termux_fix)
}

pub(crate) fn fix_from_owntracks_value(
    v: &serde_json::Value,
) -> Option<phonekit_domain::LocationFix> {
    let lat = v["lat"].as_f64()?;
    let lon = v["lon"].as_f64()?;
    // History lines store the epoch under "time" (render_location_json);
    // live OwnTracks payloads carry numeric "tst".
    let tst = v["tst"].as_u64().or_else(|| {
        v["time"]
            .as_str()
            .and_then(|s| s.trim().parse::<u64>().ok())
    });
    Some(phonekit_domain::LocationFix {
        lat,
        lon,
        time: tst.map(|t| t.to_string()).unwrap_or_default(),
        tst_epoch: tst,
        speed_mps: v["vel"].as_f64(),
        course_deg: v["cog"].as_f64(),
    })
}

pub(crate) fn load_history_from(root: &Path) -> Vec<phonekit_domain::LocationFix> {
    read_tail_text(&root.join("owntracks-history.jsonl"), 1_048_576)
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter_map(|v| fix_from_owntracks_value(&v))
        .collect()
}

/// Port adapter for `phonekit_domain::LocationHistory` over the
/// OwnTracks JSONL history under `home`.
#[derive(Clone)]
pub struct FileLocationHistory {
    home: PathBuf,
}

impl FileLocationHistory {
    pub fn new(home: PathBuf) -> Self {
        FileLocationHistory { home }
    }
}

impl phonekit_domain::LocationHistory for FileLocationHistory {
    fn latest(&self) -> Option<phonekit_domain::LocationFix> {
        load_history_from(&self.home).last().cloned()
    }

    fn history(&self) -> Vec<phonekit_domain::LocationFix> {
        load_history_from(&self.home)
    }

    fn append(&self, fix: &phonekit_domain::LocationFix) -> Result<(), PhonekitError> {
        append_line(
            &self.home.join("owntracks-history.jsonl"),
            &phonekit_domain::render_location_json(fix),
        )
    }
}
