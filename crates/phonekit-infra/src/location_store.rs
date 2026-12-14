//! SQLite adapter for the shared location store; the schema
//! contract lives in `phonekit_domain::location_record`.
//!
//! Topology (decided 2026-12-13): ONE writer per database file.
//! The Mac holds the canonical store; the phone keeps a local
//! outbox (`synced = 0`) and pushes rows over HTTP to the Mac's
//! `/events` endpoint. The database file itself must never be
//! Syncthing-synced between devices: SQLite locking is unsafe on
//! network/synced filesystems and concurrent writers corrupt it.

use phonekit_domain::location_record::{LocationRecord, LocationSource, SCHEMA_SQL};
use phonekit_domain::PhonekitError;
use rusqlite::{params, Connection, OptionalExtension};
use std::io::{Read as _, Write as _};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::{Duration, SystemTime};

use crate::{home, read_config};

/// Port the Mac ingest receiver listens on (tailnet-forwarded).
pub const MAC_INGEST_PORT: u16 = 8401;

fn io_err(context: &str, e: impl std::fmt::Display) -> PhonekitError {
    PhonekitError::Io(format!("{context}: {e}"))
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn row_to_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<LocationRecord> {
    let source: String = row.get("source")?;
    let ts: i64 = row.get("ts_epoch")?;
    Ok(LocationRecord {
        id: row.get("id")?,
        ts_epoch: u64::try_from(ts).unwrap_or(0),
        lat: row.get("lat")?,
        lon: row.get("lon")?,
        accuracy_m: row.get("accuracy_m")?,
        speed_mps: row.get("speed_mps")?,
        course_deg: row.get("course_deg")?,
        altitude_m: row.get("altitude_m")?,
        source: LocationSource::parse_tag(&source).unwrap_or(LocationSource::Manual),
        device: row.get("device")?,
        raw_json: row.get("raw_json")?,
    })
}

pub struct LocationStore {
    conn: Connection,
}

impl LocationStore {
    /// Opens (creating if needed) a store at `path` and runs the
    /// idempotent schema migration.
    pub fn open(path: &Path) -> Result<Self, PhonekitError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| io_err(&format!("mkdir {}", parent.display()), e))?;
        }
        let conn =
            Connection::open(path).map_err(|e| io_err(&format!("open {}", path.display()), e))?;
        let store = LocationStore { conn };
        store.migrate()?;
        Ok(store)
    }

    #[cfg(test)]
    fn open_in_memory() -> Result<Self, PhonekitError> {
        let store = LocationStore {
            conn: Connection::open_in_memory().map_err(|e| io_err("open memory db", e))?,
        };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<(), PhonekitError> {
        self.conn
            .execute_batch(SCHEMA_SQL)
            .map_err(|e| io_err("migrate schema", e))
    }

    /// INSERT OR IGNORE: returns true when the row was new. `synced`
    /// is the outbox flag (false on the phone, true on the Mac).
    pub fn insert(&self, rec: &LocationRecord, synced: bool) -> Result<bool, PhonekitError> {
        let ts = i64::try_from(rec.ts_epoch).unwrap_or(i64::MAX);
        let n = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO locations
                   (id, ts_epoch, lat, lon, accuracy_m, speed_mps, course_deg,
                    altitude_m, source, device, raw_json, synced, stored_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    rec.id,
                    ts,
                    rec.lat,
                    rec.lon,
                    rec.accuracy_m,
                    rec.speed_mps,
                    rec.course_deg,
                    rec.altitude_m,
                    rec.source.as_str(),
                    rec.device,
                    rec.raw_json,
                    if synced { 1 } else { 0 },
                    now_epoch() as i64,
                ],
            )
            .map_err(|e| io_err("insert location", e))?;
        Ok(n == 1)
    }

    pub fn count(&self) -> Result<usize, PhonekitError> {
        let n: i64 = self
            .conn
            .query_row("SELECT count(*) FROM locations", [], |r| r.get(0))
            .map_err(|e| io_err("count locations", e))?;
        Ok(usize::try_from(n).unwrap_or(0))
    }

    pub fn latest(&self) -> Result<Option<LocationRecord>, PhonekitError> {
        self.conn
            .query_row(
                "SELECT * FROM locations ORDER BY ts_epoch DESC LIMIT 1",
                [],
                row_to_record,
            )
            .optional()
            .map_err(|e| io_err("latest location", e))
    }

    pub fn latest_by_source(
        &self,
        source: LocationSource,
    ) -> Result<Option<LocationRecord>, PhonekitError> {
        self.conn
            .query_row(
                "SELECT * FROM locations WHERE source = ?1 ORDER BY ts_epoch DESC LIMIT 1",
                [source.as_str()],
                row_to_record,
            )
            .optional()
            .map_err(|e| io_err("latest location by source", e))
    }

    /// Oldest-first full history (bounded by the tail of the last
    /// `limit` rows).
    pub fn history(&self, limit: usize) -> Result<Vec<LocationRecord>, PhonekitError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT * FROM (
                   SELECT * FROM locations ORDER BY ts_epoch DESC LIMIT ?1
                 ) ORDER BY ts_epoch ASC",
            )
            .map_err(|e| io_err("prepare history", e))?;
        let rows = stmt
            .query_map([limit as i64], row_to_record)
            .map_err(|e| io_err("query history", e))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| io_err("read history", e))
    }

    pub fn all(&self) -> Result<Vec<LocationRecord>, PhonekitError> {
        let mut stmt = self
            .conn
            .prepare("SELECT * FROM locations ORDER BY ts_epoch ASC")
            .map_err(|e| io_err("prepare all", e))?;
        let rows = stmt
            .query_map([], row_to_record)
            .map_err(|e| io_err("query all", e))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| io_err("read all", e))
    }

    pub fn unsynced(&self, limit: usize) -> Result<Vec<LocationRecord>, PhonekitError> {
        let mut stmt = self
            .conn
            .prepare("SELECT * FROM locations WHERE synced = 0 ORDER BY ts_epoch ASC LIMIT ?1")
            .map_err(|e| io_err("prepare unsynced", e))?;
        let rows = stmt
            .query_map([limit as i64], row_to_record)
            .map_err(|e| io_err("query unsynced", e))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| io_err("read unsynced", e))
    }

    pub fn mark_synced(&self, ids: &[String]) -> Result<(), PhonekitError> {
        for id in ids {
            self.conn
                .execute("UPDATE locations SET synced = 1 WHERE id = ?1", [id])
                .map_err(|e| io_err("mark synced", e))?;
        }
        Ok(())
    }

    /// Imports legacy JSONL history (`{"lat":..,"lon":..,"time":"<epoch>"}`).
    /// Idempotent: rows collapse on the natural key, so it is safe to
    /// run on every open. Returns the number of newly inserted rows.
    pub fn import_jsonl(
        &self,
        path: &Path,
        source: LocationSource,
        device: &str,
    ) -> Result<usize, PhonekitError> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(_) => return Ok(0),
        };
        let mut inserted = 0;
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            let (Some(lat), Some(lon)) = (v["lat"].as_f64(), v["lon"].as_f64()) else {
                continue;
            };
            let tst = v["time"]
                .as_str()
                .and_then(|s| s.trim().parse::<u64>().ok())
                .or_else(|| v["tst"].as_u64());
            let fix = phonekit_domain::LocationFix {
                lat,
                lon,
                time: tst.map(|t| t.to_string()).unwrap_or_default(),
                tst_epoch: tst,
                speed_mps: v["vel"].as_f64(),
                course_deg: v["cog"].as_f64(),
            };
            if let Some(rec) = LocationRecord::from_fix(&fix, source, device) {
                if self.insert(&rec, true)? {
                    inserted += 1;
                }
            }
        }
        Ok(inserted)
    }
}

/// Compact wire JSON for the outbox push (raw_json stays local).
pub fn record_to_json(rec: &LocationRecord) -> String {
    fn opt(v: Option<f64>) -> String {
        v.map(|n| n.to_string())
            .unwrap_or_else(|| "null".to_string())
    }
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        "{{\"id\":\"{}\",\"ts\":{},\"lat\":{},\"lon\":{},\"acc\":{},\"speed\":{},\"course\":{},\"alt\":{},\"source\":\"{}\",\"device\":\"{}\"}}",
        esc(&rec.id),
        rec.ts_epoch,
        rec.lat,
        rec.lon,
        opt(rec.accuracy_m),
        opt(rec.speed_mps),
        opt(rec.course_deg),
        opt(rec.altitude_m),
        rec.source.as_str(),
        esc(&rec.device),
    )
}

/// Inverse of `record_to_json` (Mac receiver side).
pub fn record_from_json(v: &serde_json::Value) -> Option<LocationRecord> {
    let id = v["id"].as_str()?.to_string();
    let ts = v["ts"].as_u64()?;
    let opt = |k: &str| v[k].as_f64();
    Some(LocationRecord {
        id,
        ts_epoch: ts,
        lat: v["lat"].as_f64()?,
        lon: v["lon"].as_f64()?,
        accuracy_m: opt("acc"),
        speed_mps: opt("speed"),
        course_deg: opt("course"),
        altitude_m: opt("alt"),
        source: LocationSource::parse_tag(v["source"].as_str()?).unwrap_or(LocationSource::Manual),
        device: v["device"].as_str().unwrap_or("unknown").to_string(),
        raw_json: None,
    })
}

/// Mac ingest address derived from `mac_host` (`user@host`) config.
/// None when unset: the outbox then just grows until configured.
pub fn mac_ingest_addr() -> Option<String> {
    let mac_host = read_config().mac_host?;
    let host = mac_host.rsplit('@').next().unwrap_or("").trim();
    if host.is_empty() {
        return None;
    }
    Some(format!("{host}:{MAC_INGEST_PORT}"))
}

/// Phone-side outbox drain: POST pending rows to the Mac `/events`
/// endpoint, mark them synced on a 200. Best-effort by design (the
/// phone may be offline from the Mac for days); rows stay queued
/// on any failure. Returns how many rows were acknowledged.
pub fn sync_location_outbox(store: &LocationStore) -> Result<usize, PhonekitError> {
    let Some(addr) = mac_ingest_addr() else {
        return Ok(0);
    };
    let pending = store.unsynced(200)?;
    if pending.is_empty() {
        return Ok(0);
    }
    let body = format!(
        "[{}]",
        pending
            .iter()
            .map(record_to_json)
            .collect::<Vec<_>>()
            .join(",")
    );
    let mut stream = addr
        .to_socket_addrs()
        .map_err(|e| io_err("resolve mac ingest", e))?
        .next()
        .ok_or_else(|| PhonekitError::Sync(format!("no address for {addr}")))
        .and_then(|sa| {
            TcpStream::connect_timeout(&sa, Duration::from_secs(3))
                .map_err(|e| io_err("connect mac ingest", e))
        })?;
    let request = format!(
        "POST /events HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| io_err("send events", e))?;
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .map_err(|e| io_err("read events response", e))?;
    if !response.starts_with("HTTP/1.1 200") {
        return Err(PhonekitError::Sync(format!(
            "mac ingest rejected events: {}",
            response.lines().next().unwrap_or("no response")
        )));
    }
    let ids: Vec<String> = pending.iter().map(|r| r.id.clone()).collect();
    store.mark_synced(&ids)?;
    Ok(ids.len())
}

/// The phone's outbox store (`~/phonekit.db`), importing the legacy
/// JSONL history once so pre-DB fixes survive the migration.
pub fn phone_location_store() -> Result<LocationStore, PhonekitError> {
    let store = LocationStore::open(&home().join("phonekit.db"))?;
    if store.count()? == 0 {
        let _ = store.import_jsonl(
            &home().join("owntracks-history.jsonl"),
            LocationSource::OwnTracks,
            "phone",
        );
    }
    Ok(store)
}

/// Records one fix in the phone outbox and immediately tries to push
/// the outbox to the Mac. Best-effort: the row is durable even when
/// the push fails.
pub fn record_location(fix: &phonekit_domain::LocationFix, source: LocationSource) -> usize {
    let Some(rec) = LocationRecord::from_fix(fix, source, "phone") else {
        return 0;
    };
    let Ok(store) = phone_location_store() else {
        return 0;
    };
    let _ = store.insert(&rec, false);
    sync_location_outbox(&store).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(ts: u64, lat: f64, lon: f64) -> LocationRecord {
        LocationRecord {
            id: LocationRecord::id_for(LocationSource::OwnTracks, ts, lat, lon),
            ts_epoch: ts,
            lat,
            lon,
            accuracy_m: Some(10.0),
            speed_mps: None,
            course_deg: None,
            altitude_m: None,
            source: LocationSource::OwnTracks,
            device: "phone".to_string(),
            raw_json: Some("{\"raw\":true}".to_string()),
        }
    }

    #[test]
    fn insert_is_idempotent_and_orders_latest() {
        let store = LocationStore::open_in_memory().expect("memory store");
        assert!(store.insert(&rec(100, 1.0, 2.0), true).expect("insert"));
        assert!(!store.insert(&rec(100, 1.0, 2.0), true).expect("replay"));
        assert!(store.insert(&rec(200, 3.0, 4.0), true).expect("insert"));
        let latest = store.latest().expect("latest").expect("some");
        assert_eq!(latest.ts_epoch, 200);
        assert_eq!(store.count().expect("count"), 2);
        let hist = store.history(10).expect("history");
        assert_eq!(
            hist.iter().map(|r| r.ts_epoch).collect::<Vec<_>>(),
            vec![100, 200]
        );
    }

    #[test]
    fn outbox_lifecycle_unsynced_then_marked() {
        let store = LocationStore::open_in_memory().expect("memory store");
        store.insert(&rec(100, 1.0, 2.0), false).expect("insert");
        store.insert(&rec(200, 3.0, 4.0), true).expect("insert");
        let pending = store.unsynced(10).expect("unsynced");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].ts_epoch, 100);
        store
            .mark_synced(&[pending[0].id.clone()])
            .expect("mark synced");
        assert_eq!(store.unsynced(10).expect("unsynced").len(), 0);
    }

    #[test]
    fn wire_json_roundtrips() {
        let original = rec(100, 34.25, -79.5);
        let v: serde_json::Value =
            serde_json::from_str(&record_to_json(&original)).expect("valid json");
        let back = record_from_json(&v).expect("roundtrip");
        assert_eq!(back.id, original.id);
        assert_eq!(back.ts_epoch, original.ts_epoch);
        assert_eq!((back.lat, back.lon), (original.lat, original.lon));
        assert_eq!(back.source, LocationSource::OwnTracks);
        assert_eq!(back.raw_json, None);
        assert_eq!(record_from_json(&serde_json::json!({"id": "x"})), None);
    }

    #[test]
    fn import_jsonl_is_idempotent() {
        let dir = std::env::temp_dir().join(format!("phonekit-store-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("history.jsonl");
        std::fs::write(
            &path,
            "{\"lat\":1.0,\"lon\":2.0,\"time\":\"100\"}\n{\"lat\":1.0,\"lon\":2.0,\"time\":\"100\"}\nnot json\n",
        )
        .expect("write");
        let store = LocationStore::open_in_memory().expect("memory store");
        assert_eq!(
            store
                .import_jsonl(&path, LocationSource::OwnTracks, "phone")
                .expect("import"),
            1
        );
        assert_eq!(
            store
                .import_jsonl(&path, LocationSource::OwnTracks, "phone")
                .expect("re-import"),
            0
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
