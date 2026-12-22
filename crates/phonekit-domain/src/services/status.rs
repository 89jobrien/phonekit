//! Status assembly: raw probe snapshot -> derived report.
//!
//! Everything except the derivations is copied verbatim from the
//! snapshot; the derivations (location age, trip miles, driving
//! label) are the only business rules here.

use crate::{BatteryReading, LocationFix, driving_label, trip_miles};

/// Raw, un-derived status inputs collected by a `StatusSource` adapter.
/// `history` and `now_epoch` feed the trip-mile derivation and are not
/// part of the report.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusSnapshot {
    pub battery: Option<BatteryReading>,
    pub disk_use_pct: Option<u8>,
    pub uptime_secs: u64,
    pub generated_at: String,
    pub services: Vec<ServiceState>,
    pub syncthing: Option<SyncthingState>,
    pub thumb_cache_files: usize,
    pub tile_packs: Vec<String>,
    pub device_name: String,
    pub location: Option<LocationFix>,
    pub history: Vec<LocationFix>,
    pub now_epoch: u64,
    pub notes: Vec<String>,
    pub audit_tail: Vec<String>,
    pub battery_levels: Vec<u8>,
    pub battery_tail: Vec<String>,
    pub page_refresh_secs: Option<u64>,
}

/// Derives the report fields the page needs (location age, trip
/// miles, driving label) and copies the rest from the snapshot.
pub fn assemble_status(snapshot: StatusSnapshot) -> StatusReport {
    let location_age_secs = snapshot
        .location
        .as_ref()
        .and_then(|fix| fix.tst_epoch)
        .map(|tst| snapshot.now_epoch.saturating_sub(tst));
    let (today_miles, total_miles) = trip_miles(&snapshot.history, snapshot.now_epoch);
    let driving_label = snapshot
        .location
        .as_ref()
        .and_then(|fix| driving_label(fix, location_age_secs));
    StatusReport {
        battery: snapshot.battery,
        disk_use_pct: snapshot.disk_use_pct,
        uptime_secs: snapshot.uptime_secs,
        generated_at: snapshot.generated_at,
        services: snapshot.services,
        syncthing: snapshot.syncthing,
        thumb_cache_files: snapshot.thumb_cache_files,
        tile_packs: snapshot.tile_packs,
        device_name: snapshot.device_name,
        location: snapshot.location,
        location_age_secs,
        today_miles,
        total_miles,
        driving_label,
        audit_tail: snapshot.audit_tail,
        battery_levels: snapshot.battery_levels,
        notes: snapshot.notes,
        battery_tail: snapshot.battery_tail,
        page_refresh_secs: snapshot.page_refresh_secs,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ServiceState {
    pub name: String,
    pub running: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SyncthingState {
    pub local_files: u64,
    pub global_files: u64,
    pub need_files: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StatusReport {
    pub battery: Option<BatteryReading>,
    pub disk_use_pct: Option<u8>,
    pub uptime_secs: u64,
    pub generated_at: String,
    pub services: Vec<ServiceState>,
    pub syncthing: Option<SyncthingState>,
    pub thumb_cache_files: usize,
    pub tile_packs: Vec<String>,
    pub device_name: String,
    pub location: Option<LocationFix>,
    pub location_age_secs: Option<u64>,
    pub today_miles: f64,
    pub total_miles: f64,
    pub driving_label: Option<String>,
    pub audit_tail: Vec<String>,
    pub battery_levels: Vec<u8>,
    pub notes: Vec<String>,
    pub battery_tail: Vec<String>,
    pub page_refresh_secs: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StatusSource;

    fn fix(lat: f64, lon: f64, tst: u64) -> LocationFix {
        LocationFix {
            lat,
            lon,
            time: tst.to_string(),
            tst_epoch: Some(tst),
            speed_mps: None,
            course_deg: None,
        }
    }

    fn snapshot() -> StatusSnapshot {
        StatusSnapshot {
            battery: None,
            disk_use_pct: None,
            uptime_secs: 0,
            generated_at: "t".to_string(),
            services: Vec::new(),
            syncthing: None,
            thumb_cache_files: 0,
            tile_packs: Vec::new(),
            device_name: "phone".to_string(),
            location: Some(LocationFix {
                lat: 34.5,
                lon: -79.3,
                time: "1000".to_string(),
                tst_epoch: Some(1000),
                speed_mps: Some(10.0),
                course_deg: Some(90.0),
            }),
            history: Vec::new(),
            now_epoch: 1060,
            notes: Vec::new(),
            audit_tail: Vec::new(),
            battery_levels: Vec::new(),
            battery_tail: Vec::new(),
            page_refresh_secs: Some(30),
        }
    }

    struct FakeSource(StatusSnapshot);

    impl StatusSource for FakeSource {
        fn snapshot(&self) -> StatusSnapshot {
            self.0.clone()
        }
    }

    #[test]
    fn assemble_status_derives_location_age_and_driving_label() {
        let report = assemble_status(FakeSource(snapshot()).snapshot());
        assert_eq!(report.location_age_secs, Some(60));
        assert_eq!(report.driving_label.as_deref(), Some("Driving 22 mph E"));
        assert_eq!(report.page_refresh_secs, Some(30));
        assert_eq!((report.today_miles, report.total_miles), (0.0, 0.0));
    }

    #[test]
    fn assemble_status_derives_trip_miles_from_history() {
        let mut snap = snapshot();
        snap.history = vec![fix(0.0, 0.0, 1000), fix(0.0, 0.01, 1100)];
        snap.now_epoch = 1100;
        let report = assemble_status(snap);
        assert!(report.total_miles > 0.0);
        assert_eq!(report.today_miles, report.total_miles);
    }
}
