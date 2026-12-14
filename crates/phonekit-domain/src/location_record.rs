//! Strongly typed persistent location records and the shared
//! SQLite schema contract (location-only, decided 2026-12-13).
//!
//! Pure logic by design: the SQLite adapter in phonekit-infra
//! executes the SQL, this module owns the record shape, the
//! deterministic natural key (idempotent ingestion: the same fix
//! arriving twice from the same source is one row), and the trip
//! math over stored rows. Every raw fix is stored; stationary
//! jitter is filtered at query time (`dedupe_fixes`) so the raw
//! data stays available for later analysis.

use super::{is_duplicate_fix, trip_miles, LocationFix};

/// Where a fix came from. Part of the natural key: the same instant
/// reported by OwnTracks and by a GPX track is two rows (each source
/// kept verbatim), while a replay of one source collapses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocationSource {
    OwnTracks,
    Gpx,
    Termux,
    /// Mac CoreLocation (Wi-Fi-based on a laptop; permission-gated).
    CoreLocation,
    /// Mac IP geolocation: coarse city-level fallback, no permission.
    IpGeo,
    Manual,
}

impl LocationSource {
    pub fn as_str(self) -> &'static str {
        match self {
            LocationSource::OwnTracks => "owntracks",
            LocationSource::Gpx => "gpx",
            LocationSource::Termux => "termux",
            LocationSource::CoreLocation => "corelocation",
            LocationSource::IpGeo => "ipgeo",
            LocationSource::Manual => "manual",
        }
    }

    /// Wire/DB tag -> source. Named `parse_tag` (not `from_str`) so it
    /// isn't mistaken for the `FromStr` trait.
    pub fn parse_tag(s: &str) -> Option<Self> {
        match s {
            "owntracks" => Some(LocationSource::OwnTracks),
            "gpx" => Some(LocationSource::Gpx),
            "termux" => Some(LocationSource::Termux),
            "corelocation" => Some(LocationSource::CoreLocation),
            "ipgeo" => Some(LocationSource::IpGeo),
            "manual" => Some(LocationSource::Manual),
            _ => None,
        }
    }
}

/// One stored fix. `id` is derived, never random, so re-ingestion
/// (outbox retry, JSONL re-import, Syncthing duplicate) is a no-op
/// via INSERT OR IGNORE.
#[derive(Debug, Clone, PartialEq)]
pub struct LocationRecord {
    pub id: String,
    pub ts_epoch: u64,
    pub lat: f64,
    pub lon: f64,
    pub accuracy_m: Option<f64>,
    pub speed_mps: Option<f64>,
    pub course_deg: Option<f64>,
    pub altitude_m: Option<f64>,
    pub source: LocationSource,
    pub device: String,
    /// Original payload (OwnTracks body, termux-location JSON, ...)
    /// kept verbatim for fields the typed columns don't cover yet.
    pub raw_json: Option<String>,
}

impl LocationRecord {
    /// Deterministic natural key. 7 decimal places ≈ 1 cm, so it
    /// only collapses true replays, not distinct fixes.
    pub fn id_for(source: LocationSource, ts_epoch: u64, lat: f64, lon: f64) -> String {
        format!("{}-{ts_epoch}-{lat:.7}-{lon:.7}", source.as_str())
    }

    /// Timestamped fixes only: without an epoch a row cannot be ordered
    /// or deduped against anything, so it is not persisted.
    pub fn from_fix(fix: &LocationFix, source: LocationSource, device: &str) -> Option<Self> {
        let ts_epoch = fix.tst_epoch?;
        Some(LocationRecord {
            id: Self::id_for(source, ts_epoch, fix.lat, fix.lon),
            ts_epoch,
            lat: fix.lat,
            lon: fix.lon,
            accuracy_m: None,
            speed_mps: fix.speed_mps,
            course_deg: fix.course_deg,
            altitude_m: None,
            source,
            device: device.to_string(),
            raw_json: None,
        })
    }

    pub fn to_fix(&self) -> LocationFix {
        LocationFix {
            lat: self.lat,
            lon: self.lon,
            time: self.ts_epoch.to_string(),
            tst_epoch: Some(self.ts_epoch),
            speed_mps: self.speed_mps,
            course_deg: self.course_deg,
        }
    }
}

/// Query-time jitter filter: keeps the first fix and any fix at
/// least 100 ft from the previous kept one. Input must be sorted by
/// timestamp (the store returns rows that way).
pub fn dedupe_fixes(fixes: &[LocationFix]) -> Vec<LocationFix> {
    let mut out: Vec<LocationFix> = Vec::with_capacity(fixes.len());
    for fix in fixes {
        match out.last() {
            Some(prev) if is_duplicate_fix(prev, fix) => {}
            _ => out.push(fix.clone()),
        }
    }
    out
}

/// (miles today, total miles) over stored records, jitter-filtered
/// per device; the largest per-device estimate wins.
///
/// Phone and Mac ride in the same RV, so summing their tracks would
/// double-count every mile. Measured independently each device
/// yields the true distance; taking the max keeps the estimate when
/// one of them is dead or frozen (the case multi-source tracking
/// exists for) instead of averaging a stale track in.
pub fn trip_miles_records(records: &[LocationRecord], now_epoch: u64) -> (f64, f64) {
    // Ip geolocation is city-level (a Verizon gateway put the Mac in
    // Charlotte while it sat in Yemassee): useless as an odometer
    // witness and actively harmful when it jumps between the two.
    let mut by_device: std::collections::BTreeMap<&str, Vec<LocationFix>> =
        std::collections::BTreeMap::new();
    for rec in records {
        if rec.source == LocationSource::IpGeo {
            continue;
        }
        by_device
            .entry(rec.device.as_str())
            .or_default()
            .push(rec.to_fix());
    }
    let mut today: f64 = 0.0;
    let mut total: f64 = 0.0;
    for (_, fixes) in by_device {
        let (t, tot) = trip_miles(&dedupe_fixes(&fixes), now_epoch);
        today = today.max(t);
        total = total.max(tot);
    }
    (today, total)
}

/// Shared schema contract, executed verbatim by every adapter
/// (phone outbox and Mac canonical store are the same shape).
/// `synced` is the outbox flag (phone rows start 0; the Mac inserts
/// everything as 1). Expression defaults are not allowed in SQLite
/// DEFAULT clauses, so `stored_at` is supplied by the adapter.
pub const SCHEMA_SQL: &str = "\
CREATE TABLE IF NOT EXISTS locations (
  id TEXT PRIMARY KEY,
  ts_epoch INTEGER NOT NULL,
  lat REAL NOT NULL,
  lon REAL NOT NULL,
  accuracy_m REAL,
  speed_mps REAL,
  course_deg REAL,
  altitude_m REAL,
  source TEXT NOT NULL,
  device TEXT NOT NULL,
  raw_json TEXT,
  synced INTEGER NOT NULL DEFAULT 0,
  stored_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_locations_ts ON locations(ts_epoch);
CREATE INDEX IF NOT EXISTS idx_locations_unsynced ON locations(synced) WHERE synced = 0;
CREATE VIEW IF NOT EXISTS daily_locations AS
  SELECT date(ts_epoch, 'unixepoch', 'localtime') AS day,
         count(*) AS fixes,
         min(ts_epoch) AS first_ts,
         max(ts_epoch) AS last_ts
  FROM locations GROUP BY day;
";

#[cfg(test)]
mod tests {
    use super::*;

    fn fix(lat: f64, lon: f64, tst: Option<u64>) -> LocationFix {
        LocationFix {
            lat,
            lon,
            time: String::new(),
            tst_epoch: tst,
            speed_mps: None,
            course_deg: None,
        }
    }

    #[test]
    fn id_is_stable_and_source_scoped() {
        let a = LocationRecord::id_for(LocationSource::OwnTracks, 100, 1.5, 2.25);
        let b = LocationRecord::id_for(LocationSource::OwnTracks, 100, 1.5, 2.25);
        assert_eq!(a, b);
        assert_eq!(a, "owntracks-100-1.5000000-2.2500000");
        assert_ne!(
            a,
            LocationRecord::id_for(LocationSource::Gpx, 100, 1.5, 2.25)
        );
        assert_ne!(
            a,
            LocationRecord::id_for(LocationSource::OwnTracks, 101, 1.5, 2.25)
        );
    }

    #[test]
    fn source_roundtrip_and_unknown() {
        for s in [
            LocationSource::OwnTracks,
            LocationSource::Gpx,
            LocationSource::Termux,
            LocationSource::CoreLocation,
            LocationSource::IpGeo,
            LocationSource::Manual,
        ] {
            assert_eq!(LocationSource::parse_tag(s.as_str()), Some(s));
        }
        assert_eq!(LocationSource::parse_tag("bogus"), None);
    }

    #[test]
    fn trip_miles_takes_max_per_device_not_sum() {
        // Phone and Mac ride together: same 1-degree leg each.
        let rec = |device: &str, lon: f64, ts: u64| LocationRecord {
            id: format!("{device}-{ts}"),
            ts_epoch: ts,
            lat: 0.0,
            lon,
            accuracy_m: None,
            speed_mps: None,
            course_deg: None,
            altitude_m: None,
            source: LocationSource::Manual,
            device: device.to_string(),
            raw_json: None,
        };
        let records = vec![
            rec("phone", 0.0, 100),
            rec("phone", 1.0, 200),
            rec("mac-1", 0.0, 100),
            rec("mac-1", 1.0, 200),
        ];
        let (today, total) = trip_miles_records(&records, 200);
        // One leg's worth, not two (sum would be ~138 mi).
        assert!((today - 69.09).abs() < 0.1);
        assert!((total - 69.09).abs() < 0.1);
        // One device alone still yields its full estimate.
        let only_mac: Vec<LocationRecord> = records
            .into_iter()
            .filter(|r| r.device == "mac-1")
            .collect();
        let (today, _) = trip_miles_records(&only_mac, 200);
        assert!((today - 69.09).abs() < 0.1);
        // Coarse IP geo never counts as travel: a 100-mile "jump"
        // between an ipgeo row and a real fix contributes nothing.
        let mut with_ip = only_mac;
        let mut ip_row = rec("mac-1", 50.0, 300);
        ip_row.source = LocationSource::IpGeo;
        with_ip.push(ip_row);
        let (today, _) = trip_miles_records(&with_ip, 300);
        assert!((today - 69.09).abs() < 0.1);
    }

    #[test]
    fn from_fix_requires_epoch_and_roundtrips() {
        assert_eq!(
            LocationRecord::from_fix(&fix(1.0, 2.0, None), LocationSource::Gpx, "phone"),
            None
        );
        let rec = LocationRecord::from_fix(
            &fix(34.5, -79.25, Some(1_797_061_573)),
            LocationSource::OwnTracks,
            "phone",
        )
        .expect("timestamped fix");
        assert_eq!(rec.ts_epoch, 1_797_061_573);
        let back = rec.to_fix();
        assert_eq!((back.lat, back.lon), (34.5, -79.25));
        assert_eq!(back.tst_epoch, Some(1_797_061_573));
        assert_eq!(back.time, "1797061573");
    }

    #[test]
    fn dedupe_collapses_stationary_jitter_only() {
        let fixes = vec![
            fix(0.0, 0.0, Some(1)),
            fix(0.0, 0.00001, Some(2)), // ~1 m: dropped
            fix(0.0, 0.01, Some(3)),    // ~1.1 km: kept
        ];
        let kept = dedupe_fixes(&fixes);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[1].lon, 0.01);
    }

    #[test]
    fn schema_declares_shared_contract() {
        assert!(SCHEMA_SQL.contains("CREATE TABLE IF NOT EXISTS locations"));
        assert!(SCHEMA_SQL.contains("id TEXT PRIMARY KEY"));
        assert!(SCHEMA_SQL.contains("synced INTEGER NOT NULL DEFAULT 0"));
        assert!(SCHEMA_SQL.contains("CREATE VIEW IF NOT EXISTS daily_locations"));
        // Idempotent migration: every statement is IF NOT EXISTS.
        assert!(!SCHEMA_SQL.contains("DROP "));
    }
}
