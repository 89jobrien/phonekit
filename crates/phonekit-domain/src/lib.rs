//! phonekit domain layer: pure business logic and port traits.
//!
//! Dependency rule: this crate depends on no infrastructure and no
//! external crates. Adapters (phonekit-infra) implement the ports
//! declared here; the binary crate (phonekit) wires them together.
//!
//! TODO(solid/module-split): this single file (1,700+ lines) mixes at
//! least five reasons to change. Split, behaviour-neutral, into:
//! - watch: WatchState/run_once state machine (currently below)
//! - battery: readings, alerts, lines, duty cycling
//! - location: fixes, GPX/OwnTracks parsing, trip miles, geofence
//! - config: PhonekitConfig + legacy key=value parsing
//! - render: HTML/JSON/text rendering (see render/mod.rs stub)
//!
//! Ports BatteryProbe/PhotoSync move to ports/mod.rs in the same pass.
pub mod location_record;
pub mod ports;
pub mod render;
pub mod services;

pub use ports::{ConfigStore, DirectoryScanner, ExifExtractor, LocationHistory, StatusSource};

#[cfg(kani)]
mod kani_proofs;

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChargeStatus {
    Charging,
    Discharging,
    Full,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatteryHealth {
    Good,
    Overheat,
    Dead,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryReading {
    pub percentage: u8,
    pub status: ChargeStatus,
    pub health: BatteryHealth,
}

pub trait BatteryProbe {
    fn read(&self) -> Result<BatteryReading, PhonekitError>;
}

pub trait PhotoSync {
    fn sync(&self, root: &Path, files: &[PathBuf]) -> Result<(), PhonekitError>;
}

pub fn format_battery_line(reading: &BatteryReading, timestamp: &str) -> String {
    format!(
        "{timestamp} level={}% status={:?} health={:?}",
        reading.percentage, reading.status, reading.health
    )
}

pub fn battery_line<P: BatteryProbe>(probe: &P, timestamp: &str) -> Result<String, PhonekitError> {
    let reading = probe.read()?;
    Ok(format_battery_line(&reading, timestamp))
}

pub type Snapshot = HashMap<PathBuf, (u64, SystemTime)>;

/// Tracks directory snapshots and decides when a stable set of changes is
/// ready to sync. Polling (not inotify) because Android shared storage is
/// served over FUSE, where inotify events are unreliable.
#[derive(Debug)]
pub struct WatchState {
    synced: Snapshot,
    last: Snapshot,
    pending_since: Option<SystemTime>,
    quiet: Duration,
}

impl WatchState {
    pub fn new(quiet: Duration) -> Self {
        WatchState {
            synced: Snapshot::new(),
            last: Snapshot::new(),
            pending_since: None,
            quiet,
        }
    }

    /// Seeds the baseline so pre-existing files are not re-synced on start.
    pub fn prime(&mut self, snap: Snapshot) {
        self.synced = snap.clone();
        self.last = snap;
        self.pending_since = None;
    }

    /// Feeds one poll. Returns files to sync once the snapshot has been
    /// stable (unchanged) for at least the quiet period.
    pub fn observe(&mut self, snap: Snapshot, now: SystemTime) -> Vec<PathBuf> {
        if snap != self.last {
            self.last = snap;
            self.pending_since = Some(now);
            return Vec::new();
        }
        let Some(since) = self.pending_since else {
            return Vec::new();
        };
        if now.duration_since(since).unwrap_or_default() < self.quiet {
            return Vec::new();
        }
        let mut changed = Vec::new();
        for (path, meta) in &self.last {
            if self.synced.get(path) != Some(meta) {
                changed.push(path.clone());
            }
        }
        self.synced = self.last.clone();
        self.pending_since = None;
        changed.sort();
        changed
    }
}

/// One watcher poll: feed the snapshot to the state machine, sync if due.
pub fn run_once<S: PhotoSync>(
    state: &mut WatchState,
    sync: &S,
    root: &Path,
    snap: Snapshot,
    now: SystemTime,
) -> Result<Vec<PathBuf>, PhonekitError> {
    let changed = state.observe(snap, now);
    if !changed.is_empty() {
        sync.sync(root, &changed)?;
    }
    Ok(changed)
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
}

pub fn format_uptime(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let minutes = (secs % 3_600) / 60;
    if days > 0 {
        format!("{days}d {hours}h {minutes}m")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

/// Parses procps `uptime` output ("up 21:12,", "up 2 days, 3:04,",
/// "up 5 min,") into seconds. /proc/uptime is SELinux-denied on Android,
/// so the command is the reliable source.
pub fn parse_uptime_output(text: &str) -> u64 {
    let Some(after) = text.split(" up ").nth(1) else {
        return 0;
    };
    let mut parts = after.split(',');
    let first = parts.next().unwrap_or("").trim();
    let parse_hm = |s: &str| -> u64 {
        let mut it = s.split(':');
        let h: u64 = it.next().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        let m: u64 = it.next().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        h * 3_600 + m * 60
    };
    if first.contains("day") {
        let days: u64 = first
            .split_whitespace()
            .next()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let rest = parts.next().unwrap_or("").trim();
        days * 86_400 + parse_hm(rest)
    } else if first.contains(':') {
        parse_hm(first)
    } else if first.contains("min") {
        first
            .split_whitespace()
            .next()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
            * 60
    } else {
        0
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExifInfo {
    pub datetime_original: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl ExifInfo {
    pub fn empty() -> Self {
        ExifInfo {
            datetime_original: None,
            width: None,
            height: None,
        }
    }
}

pub fn is_image_path(path: &Path) -> bool {
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) => matches!(ext.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png"),
        None => false,
    }
}

fn escape_json(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

pub fn format_index_line(rel: &str, size: u64, info: &ExifInfo) -> String {
    let dt = info
        .datetime_original
        .as_ref()
        .map(|d| format!("\"{}\"", escape_json(d)))
        .unwrap_or_else(|| "null".to_string());
    let w = info
        .width
        .map(|v| v.to_string())
        .unwrap_or_else(|| "null".to_string());
    let h = info
        .height
        .map(|v| v.to_string())
        .unwrap_or_else(|| "null".to_string());
    format!(
        "{{\"path\":\"{}\",\"size\":{size},\"datetime_original\":{dt},\"width\":{w},\"height\":{h}}}",
        escape_json(rel)
    )
}

/// Threshold crossings worth surfacing on the Mac.
pub fn battery_alert(prev: &BatteryReading, cur: &BatteryReading) -> Option<&'static str> {
    if cur.status == ChargeStatus::Discharging && prev.percentage >= 20 && cur.percentage < 20 {
        return Some("low-battery");
    }
    if cur.status == ChargeStatus::Full && prev.status != ChargeStatus::Full {
        return Some("charged-full");
    }
    None
}

pub fn format_netinfo_line(timestamp: &str, addrs: &[(String, String)]) -> String {
    if addrs.is_empty() {
        return format!("{timestamp} addrs=none");
    }
    let joined = addrs
        .iter()
        .map(|(iface, ip)| format!("{iface}:{ip}"))
        .collect::<Vec<_>>()
        .join(",");
    format!("{timestamp} addrs={joined}")
}

pub fn format_storage_report(rows: &[(String, u64)]) -> String {
    let mut sorted = rows.to_vec();
    sorted.sort_by_key(|b| std::cmp::Reverse(b.1));
    let mut out = String::from("storage report");
    for (path, kb) in &sorted {
        out.push_str(&format!("\n{path}\t{} MiB", kb / 1024));
    }
    let total: u64 = sorted.iter().map(|r| r.1).sum();
    out.push_str(&format!("\nTOTAL\t{} MiB", total / 1024));
    out
}

pub fn render_battery_json(reading: &BatteryReading) -> String {
    format!(
        "{{\"percentage\":{},\"status\":\"{:?}\",\"health\":\"{:?}\"}}",
        reading.percentage, reading.status, reading.health
    )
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

pub fn format_dedupe_report(groups: &[(String, Vec<String>)]) -> String {
    if groups.is_empty() {
        return "no duplicates found".to_string();
    }
    let mut out = format!("{} duplicate group(s)", groups.len());
    for (hash, paths) in groups {
        let short: String = hash.chars().take(8).collect();
        out.push_str(&format!("\n{short}"));
        for p in paths {
            out.push_str(&format!("\n  {p}"));
        }
    }
    out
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

/// Files modified after `cutoff`, sorted (hook-sync incremental filter).
pub fn newer_than(snap: &Snapshot, cutoff: SystemTime) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = snap
        .iter()
        .filter(|(_, (_, modified))| *modified > cutoff)
        .map(|(p, _)| p.clone())
        .collect();
    files.sort();
    files
}

pub fn render_gallery_html(entries: &[String]) -> String {
    let mut items = String::new();
    for rel in entries {
        let href = href_for_note(rel);
        items.push_str(&format!(
            "<figure><a href=\"/img/{href}\"><img loading=\"lazy\" src=\"/thumb/{href}\" alt=\"{}\"></a></figure>",
            escape_html(rel)
        ));
    }
    if items.is_empty() {
        items.push_str("<p><em>no photos yet</em></p>");
    }
    format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>gallery</title>\
         <style>body{{font-family:system-ui,sans-serif;background:#111;color:#eee;max-width:900px;margin:2rem auto;padding:0 1rem}}a{{color:#8ab4ff}}.grid{{display:grid;grid-template-columns:repeat(auto-fill,minmax(160px,1fr));gap:.75rem}}figure{{margin:0}}img{{width:100%;height:auto;border-radius:6px;display:block}}</style>\
         </head><body><p><a href=\"/\">← status</a></p><h1>Gallery</h1><div class=\"grid\">{items}</div></body></html>"
    )
}

pub fn format_bwtest_line(timestamp: &str, bytes: u64, elapsed_secs: f64) -> String {
    let mbps = if elapsed_secs > 0.0 {
        bytes as f64 / elapsed_secs / 1_000_000.0
    } else {
        0.0
    };
    format!("{timestamp} bytes={bytes} secs={elapsed_secs:.2} mbps={mbps:.2}")
}

pub fn render_status_json(report: &StatusReport) -> String {
    let battery = match &report.battery {
        Some(b) => render_battery_json(b),
        None => "null".to_string(),
    };
    let disk = report
        .disk_use_pct
        .map(|p| p.to_string())
        .unwrap_or_else(|| "null".to_string());
    let services: Vec<String> = report
        .services
        .iter()
        .map(|s| {
            format!(
                "{{\"name\":\"{}\",\"running\":{}}}",
                escape_json(&s.name),
                s.running
            )
        })
        .collect();
    let syncthing = match &report.syncthing {
        Some(s) => format!(
            "{{\"local_files\":{},\"global_files\":{},\"need_files\":{}}}",
            s.local_files, s.global_files, s.need_files
        ),
        None => "null".to_string(),
    };
    let notes: Vec<String> = report
        .notes
        .iter()
        .map(|n| format!("\"{}\"", escape_json(n)))
        .collect();
    let tail: Vec<String> = report
        .battery_tail
        .iter()
        .map(|l| format!("\"{}\"", escape_json(l)))
        .collect();
    let device_json = escape_json(&report.device_name);
    let tile_packs: Vec<String> = report
        .tile_packs
        .iter()
        .map(|p| format!("\"{}\"", escape_json(p)))
        .collect();
    let today_miles = report.today_miles;
    let total_miles = report.total_miles;
    let driving_json = match &report.driving_label {
        Some(label) => format!("\"{}\"", escape_json(label)),
        None => "null".to_string(),
    };
    let audit_tail_json: Vec<String> = report
        .audit_tail
        .iter()
        .map(|l| format!("\"{}\"", escape_json(l)))
        .collect();
    let audit_tail_json = audit_tail_json.join(",");
    let battery_levels_json: Vec<String> = report
        .battery_levels
        .iter()
        .map(|l| l.to_string())
        .collect();
    let battery_levels_json = battery_levels_json.join(",");
    let location = match &report.location {
        Some(fix) => render_location_json(fix),
        None => "null".to_string(),
    };
    let location_age = report
        .location_age_secs
        .map(|a| a.to_string())
        .unwrap_or_else(|| "null".to_string());
    format!(
        "{{\"device_name\":\"{}\",\"generated_at\":\"{}\",\"battery\":{battery},\"disk_use_pct\":{disk},\"uptime_secs\":{},\"services\":[{}],\"syncthing\":{syncthing},\"thumb_cache_files\":{},\"tile_packs\":[{}],\"location\":{location},\"location_age_secs\":{location_age},\"today_miles\":{today_miles},\"total_miles\":{total_miles},\"driving\":{driving_json},\"audit_tail\":[{audit_tail_json}],\"battery_levels\":[{battery_levels_json}],\"notes\":[{}],\"battery_tail\":[{}]}}",
        device_json,
        escape_json(&report.generated_at),
        report.uptime_secs,
        services.join(","),
        report.thumb_cache_files,
        tile_packs.join(","),
        notes.join(","),
        tail.join(",")
    )
}

pub fn render_status_text(report: &StatusReport) -> String {
    let battery = match &report.battery {
        Some(b) => format!("{}% {:?} {:?}", b.percentage, b.status, b.health),
        None => "unavailable".to_string(),
    };
    let disk = match report.disk_use_pct {
        Some(p) => format!("{p}% used"),
        None => "unavailable".to_string(),
    };
    let mut out = format!(
        "device: {}\nupdated {}\nbattery: {battery}\ndisk: {disk}\nuptime: {}\n",
        report.device_name,
        report.generated_at,
        format_uptime(report.uptime_secs)
    );
    for svc in &report.services {
        let state = if svc.running { "up" } else { "DOWN" };
        out.push_str(&format!("service {}: {state}\n", svc.name));
    }
    match &report.syncthing {
        Some(s) => out.push_str(&format!(
            "syncthing DCIM: {}/{}, {} needed\n",
            s.local_files, s.global_files, s.need_files
        )),
        None => out.push_str("syncthing DCIM: unavailable\n"),
    }
    match &report.location {
        Some(fix) => {
            let when = match report.location_age_secs {
                Some(age) => format_age(age),
                None => fix.time.clone(),
            };
            out.push_str(&format!("location: {}, {} ({when})\n", fix.lat, fix.lon));
        }
        None => out.push_str("location: unavailable\n"),
    }
    out.push_str(&format!(
        "driven today: {:.1} mi (total {:.1} mi)\n",
        report.today_miles, report.total_miles
    ));
    if let Some(label) = &report.driving_label {
        out.push_str(&format!("{label}\n"));
    }
    if report.tile_packs.is_empty() {
        out.push_str("tile packs: none\n");
    } else {
        out.push_str(&format!("tile packs: {}\n", report.tile_packs.join(", ")));
    }
    out.push_str(&format!(
        "thumb cache: {} files\nnotes: {}\n",
        report.thumb_cache_files,
        report.notes.len()
    ));
    out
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

#[derive(Debug, Clone, PartialEq)]
pub struct LocationFix {
    pub lat: f64,
    pub lon: f64,
    pub time: String,
    pub tst_epoch: Option<u64>,
    pub speed_mps: Option<f64>,
    pub course_deg: Option<f64>,
}

/// Extracts the last track point from GPX text (GPS Logger output).
pub fn parse_last_gpx_point(text: &str) -> Option<LocationFix> {
    let start = text.rfind("<trkpt")?;
    let segment = &text[start..];
    let attr = |name: &str| -> Option<f64> {
        let pat = format!("{name}=\"");
        let i = segment.find(&pat)? + pat.len();
        let rest = &segment[i..];
        let end = rest.find('"')?;
        rest[..end].parse().ok()
    };
    let lat = attr("lat")?;
    let lon = attr("lon")?;
    let time = segment
        .split("<time>")
        .nth(1)
        .and_then(|s| s.split("</time>").next())
        .unwrap_or("")
        .to_string();
    let tst_epoch = parse_iso8601_epoch(&time);
    Some(LocationFix {
        lat,
        lon,
        time,
        tst_epoch,
        speed_mps: None,
        course_deg: None,
    })
}

/// Parses a GPX `<time>` timestamp ("2026-12-12T02:46:13Z", fractional
/// seconds and ±HH:MM offsets accepted) into epoch seconds. Returns
/// None on malformed or out-of-range input. Hand-rolled: this crate
/// has no date/time dependency.
pub fn parse_iso8601_epoch(text: &str) -> Option<u64> {
    let text = text.trim();
    let (date, rest) = text.split_once(['T', ' '])?;
    let mut dparts = date.split('-');
    let year: i64 = dparts.next()?.parse().ok()?;
    let month: u32 = dparts.next()?.parse().ok()?;
    let day: u32 = dparts.next()?.parse().ok()?;
    // Year clamped to a plausible GPX range: also keeps the
    // days-from-civil arithmetic far from overflow on hostile input
    // (parse_last_gpx_point has a never-panics property test).
    if dparts.next().is_some()
        || !(1970..=2100).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
    {
        return None;
    }
    // Zone: trailing Z, no zone (naive = UTC), or ±HH:MM / ±HHMM
    // offset after the clock. The date part is already split off, so
    // the first '+'/'-' in `rest` can only start the zone.
    let (clock, offset_secs): (&str, i64) = if let Some(stripped) = rest.strip_suffix('Z') {
        (stripped, 0)
    } else if let Some(z) = rest.find(['+', '-']) {
        let (head, zone) = rest.split_at(z);
        let sign: i64 = if zone.starts_with('-') { -1 } else { 1 };
        let digits: String = zone[1..].chars().filter(|c| *c != ':').collect();
        if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let hours: i64 = digits[..2].parse().ok()?;
        let mins: i64 = digits[2..].parse().ok()?;
        if hours > 23 || mins > 59 {
            return None;
        }
        (head, sign * (hours * 3600 + mins * 60))
    } else {
        (rest, 0)
    };
    let clock = clock.split('.').next()?;
    let mut tparts = clock.split(':');
    let hour: i64 = tparts.next()?.parse().ok()?;
    let min: i64 = tparts.next()?.parse().ok()?;
    let sec: i64 = tparts.next().unwrap_or("0").parse().ok()?;
    if tparts.next().is_some()
        || !(0..24).contains(&hour)
        || !(0..60).contains(&min)
        || !(0..=60).contains(&sec)
    {
        return None;
    }
    // Days from civil (Howard Hinnant's algorithm), epoch 1970-01-01.
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = ((month + 9) % 12) as i64;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let epoch = days * 86_400 + hour * 3600 + min * 60 + sec - offset_secs;
    u64::try_from(epoch).ok()
}

/// Parses `termux-location` JSON output into a fix. Field names per
/// the Termux:API contract (`latitude`, `longitude`, `speed` m/s,
/// `bearing`, `time`); short aliases (`lat`/`lon`/`lng`) accepted.
/// `time` may be epoch seconds, epoch milliseconds, a numeric
/// string, or ISO-8601. Hand-parsed (no serde in this crate) and
/// total: arbitrary input yields None, never a panic. This is the
/// fallback source that keeps coords fresh when OwnTracks' app
/// replays a cached fix: the watch loop polls it directly instead
/// of depending on a second app's background service.
pub fn parse_termux_location(text: &str) -> Option<LocationFix> {
    fn json_num(text: &str, key: &str) -> Option<f64> {
        let pat = format!("\"{key}\"");
        let i = text.find(&pat)? + pat.len();
        let rest = text[i..].trim_start().strip_prefix(':')?.trim_start();
        let end = rest
            .find(|c: char| {
                !(c.is_ascii_digit() || c == '-' || c == '.' || c == 'e' || c == 'E' || c == '+')
            })
            .unwrap_or(rest.len());
        rest[..end].parse().ok()
    }
    fn epoch_from(v: f64) -> Option<u64> {
        if v < 0.0 {
            None
        } else if v > 1.0e11 {
            Some((v / 1000.0) as u64)
        } else {
            Some(v as u64)
        }
    }
    fn json_epoch(text: &str) -> Option<u64> {
        if let Some(v) = json_num(text, "time") {
            return epoch_from(v);
        }
        let pat = "\"time\"";
        let i = text.find(pat)? + pat.len();
        let rest = text[i..].trim_start().strip_prefix(':')?.trim_start();
        let quoted = rest.strip_prefix('"')?;
        let content = quoted.split('"').next()?;
        content
            .trim()
            .parse::<u64>()
            .ok()
            .and_then(|v| epoch_from(v as f64))
            .or_else(|| parse_iso8601_epoch(content.trim()))
    }
    let lat = json_num(text, "latitude").or_else(|| json_num(text, "lat"))?;
    let lon = json_num(text, "longitude")
        .or_else(|| json_num(text, "lon"))
        .or_else(|| json_num(text, "lng"))?;
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return None;
    }
    let tst_epoch = json_epoch(text);
    Some(LocationFix {
        lat,
        lon,
        time: tst_epoch.map(|t| t.to_string()).unwrap_or_default(),
        tst_epoch,
        speed_mps: json_num(text, "speed"),
        course_deg: json_num(text, "bearing").or_else(|| json_num(text, "course")),
    })
}

/// Newest fix of two sources (live OwnTracks post vs GPX tail), by
/// epoch timestamp. A timestamped fix always beats an untimestamped
/// one; on a tie the first argument (the live source) wins. Replaces
/// "OwnTracks file wins unconditionally", which let a replayed stale
/// OwnTracks fix shadow fresher GPX data forever.
pub fn newest_fix(live: Option<LocationFix>, gpx: Option<LocationFix>) -> Option<LocationFix> {
    match (live, gpx) {
        (Some(l), Some(g)) => match (l.tst_epoch, g.tst_epoch) {
            (Some(lt), Some(gt)) if gt > lt => Some(g),
            (None, Some(_)) => Some(g),
            _ => Some(l),
        },
        (l, None) => l,
        (None, g) => g,
    }
}

/// True when an incoming fix is a replay of (or older than) the fix
/// already stored: its timestamp is not newer than the stored one.
/// OwnTracks re-publishes its retained last-known location verbatim
/// (same tst, same batt) whenever Android serves it from cache, so
/// accepting those POSTs would rewind the displayed location and
/// re-append history. Untimestamped fixes are never stale — there is
/// nothing to compare.
pub fn is_stale_fix(existing_tst: Option<u64>, incoming_tst: Option<u64>) -> bool {
    match (existing_tst, incoming_tst) {
        (Some(existing), Some(incoming)) => incoming <= existing,
        _ => false,
    }
}

pub fn render_location_json(fix: &LocationFix) -> String {
    // Epoch string when known (OwnTracks tst, or GPX time parsed to an
    // epoch), raw time string otherwise. Consumers (SwiftBar age,
    // history replay) parse `time` as u64, so GPX fixes must render
    // numeric too or they look permanently stale/undated downstream.
    let time = fix
        .tst_epoch
        .map(|t| t.to_string())
        .unwrap_or_else(|| fix.time.clone());
    format!(
        "{{\"lat\":{},\"lon\":{},\"time\":\"{}\"}}",
        fix.lat,
        fix.lon,
        escape_json(&time)
    )
}

pub fn format_age(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3_600 {
        format!("{}m ago", secs / 60)
    } else {
        format!("{}h ago", secs / 3_600)
    }
}

/// Slippy-map tile coordinates: (tile_x, tile_y, frac_x, frac_y @ 0..1).
pub fn map_tile(lat: f64, lon: f64, zoom: u32) -> (u32, u32, f64, f64) {
    let n = 2f64.powi(zoom as i32);
    let lat_rad = lat.to_radians();
    let x = n * (lon + 180.0) / 360.0;
    let y = n * (1.0 - ((lat_rad.tan() + 1.0 / lat_rad.cos()).ln() / std::f64::consts::PI)) / 2.0;
    let tx = (x.floor() as u32).min(n as u32 - 1);
    let ty = (y.floor() as u32).min(n as u32 - 1);
    (tx, ty, x - x.floor(), y - y.floor())
}

pub fn valid_tile(zoom: u32, x: u32, y: u32) -> bool {
    if zoom > 19 {
        return false;
    }
    let max = 1u32 << zoom;
    x < max && y < max
}

pub fn render_map_html(fix: &LocationFix) -> String {
    const ZOOM: u32 = 15;
    let (tx, ty, fx, fy) = map_tile(fix.lat, fix.lon, ZOOM);
    let px = fx * 256.0;
    let py = fy * 256.0;
    let mut tiles = String::new();
    for dy in -1i32..=1 {
        for dx in -1i32..=1 {
            let left = 192.0 - px + dx as f64 * 256.0;
            let top = 192.0 - py + dy as f64 * 256.0;
            tiles.push_str(&format!(
                "<img alt=\"\" loading=\"lazy\" style=\"left:{left:.0}px;top:{top:.0}px\" src=\"/tile/{ZOOM}/{}/{}.png\">",
                (tx as i32 + dx).max(0),
                (ty as i32 + dy).max(0)
            ));
        }
    }
    format!(
        "<div class=\"map\">{tiles}<div class=\"marker\"></div></div><p><small>Map © <a href=\"https://www.openstreetmap.org/copyright\">OpenStreetMap</a> contributors</small> · <a href=\"/map\">Open interactive map</a></p>"
    )
}

/// Parses `device_name=...` from phonekit config text (key=value lines,
/// `#` comments ignored). Returns None when unset or empty.
#[derive(Debug, Clone, PartialEq)]
pub struct PhonekitConfig {
    pub device_name: Option<String>,
    pub watch_quiet_secs: Option<u64>,
    pub tile_fetch_enabled: bool,
    pub mac_host: Option<String>,
    pub mac_key: Option<String>,
    pub mac_backup_dir: Option<String>,
    pub serve_addr: Option<String>,
    pub geofence_lat: Option<f64>,
    pub geofence_lon: Option<f64>,
    pub geofence_radius_m: Option<u64>,
}

impl Default for PhonekitConfig {
    fn default() -> Self {
        PhonekitConfig {
            device_name: None,
            watch_quiet_secs: None,
            tile_fetch_enabled: true,
            mac_host: None,
            mac_key: None,
            mac_backup_dir: None,
            serve_addr: None,
            geofence_lat: None,
            geofence_lon: None,
            geofence_radius_m: None,
        }
    }
}

pub fn parse_config(text: &str) -> PhonekitConfig {
    let mut cfg = PhonekitConfig::default();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let value = value.trim();
            match key.trim() {
                "device_name" => {
                    if !value.is_empty() {
                        cfg.device_name = Some(value.to_string());
                    }
                }
                "watch_quiet_secs" => {
                    if let Ok(n) = value.parse::<u64>() {
                        cfg.watch_quiet_secs = Some(n);
                    }
                }
                "geofence_lat" => {
                    if let Ok(n) = value.parse::<f64>() {
                        cfg.geofence_lat = Some(n);
                    }
                }
                "geofence_lon" => {
                    if let Ok(n) = value.parse::<f64>() {
                        cfg.geofence_lon = Some(n);
                    }
                }
                "geofence_radius_m" => {
                    if let Ok(n) = value.parse::<u64>() {
                        cfg.geofence_radius_m = Some(n);
                    }
                }
                "mac_host" => {
                    if !value.is_empty() {
                        cfg.mac_host = Some(value.to_string());
                    }
                }
                "mac_key" => {
                    if !value.is_empty() {
                        cfg.mac_key = Some(value.to_string());
                    }
                }
                "mac_backup_dir" => {
                    if !value.is_empty() {
                        cfg.mac_backup_dir = Some(value.to_string());
                    }
                }
                "serve_addr" => {
                    if !value.is_empty() {
                        cfg.serve_addr = Some(value.to_string());
                    }
                }
                "tile_fetch_enabled" => {
                    cfg.tile_fetch_enabled = !matches!(value, "false" | "off" | "0");
                }
                _ => {}
            }
        }
    }
    cfg
}

pub fn valid_quiet_secs(v: u64) -> u64 {
    v.clamp(5, 3600)
}

pub fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(b) => {
                        out.push(b);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

pub fn parse_form(body: &str) -> Vec<(String, String)> {
    body.split('&')
        .filter(|p| !p.is_empty())
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            (url_decode(k), url_decode(v))
        })
        .collect()
}

pub fn render_settings_html(cfg: &PhonekitConfig, saved: bool) -> String {
    let note = if saved { "<p>Saved ✓</p>" } else { "" };
    let device_val = escape_html(cfg.device_name.as_deref().unwrap_or(""));
    let quiet_val = cfg
        .watch_quiet_secs
        .map(|q| q.to_string())
        .unwrap_or_default();
    let geo_lat_val = cfg.geofence_lat.map(|v| v.to_string()).unwrap_or_default();
    let geo_lon_val = cfg.geofence_lon.map(|v| v.to_string()).unwrap_or_default();
    let geo_radius_val = cfg
        .geofence_radius_m
        .map(|v| v.to_string())
        .unwrap_or_default();
    let (enabled_sel, disabled_sel) = if cfg.tile_fetch_enabled {
        (" selected", "")
    } else {
        ("", " selected")
    };
    format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>phonekit settings</title>\
         <style>body{{font-family:system-ui,sans-serif;background:#111;color:#eee;max-width:720px;margin:2rem auto;padding:0 1rem}}a{{color:#8ab4ff}}label{{display:block;margin:1rem 0}}input,select{{display:block;margin-top:.25rem;padding:.4rem;background:#222;color:#eee;border:1px solid #444;border-radius:4px}}button{{padding:.5rem 1rem}}</style>\
         </head><body><p><a href=\"/\">← status</a></p><h1>phonekit settings</h1>{note}\
         <form method=\"post\" action=\"/settings\">\
         <label>Device name<input name=\"device_name\" value=\"{device_val}\"></label>\
         <label>Watch quiet period (seconds, 5-3600, blank = 60s default)<input name=\"watch_quiet_secs\" type=\"number\" min=\"5\" max=\"3600\" value=\"{quiet_val}\"></label>\
         <label>Tile fetching (server-side fetch on cache/mbtiles miss)<select name=\"tile_fetch_enabled\"><option value=\"enabled\"{enabled_sel}>Enabled</option><option value=\"disabled\"{disabled_sel}>Disabled (cache/mbtiles only)</option></select></label>\
         <label>Geofence latitude (blank = off)<input name=\"geofence_lat\" type=\"number\" step=\"any\" value=\"{geo_lat_val}\"></label>\
         <label>Geofence longitude<input name=\"geofence_lon\" type=\"number\" step=\"any\" value=\"{geo_lon_val}\"></label>\
         <label>Geofence radius (meters, blank = 500)<input name=\"geofence_radius_m\" type=\"number\" min=\"50\" max=\"100000\" value=\"{geo_radius_val}\"></label>\
         <button type=\"submit\">Save</button></form>\
         <p>Device name and tile fetching apply immediately. Quiet period applies on next watch restart.</p>\
         </body></html>"
    )
}

pub fn haversine_mi(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let r = 3958.8;
    let dlat = (lat2 - lat1).to_radians();
    let dlon = (lon2 - lon1).to_radians();
    let a = (dlat / 2.0).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (dlon / 2.0).sin().powi(2);
    2.0 * r * a.sqrt().asin()
}

/// (miles driven today UTC, total miles) over timestamped fixes.
pub fn trip_miles(fixes: &[LocationFix], now_epoch: u64) -> (f64, f64) {
    let mut timed: Vec<(u64, &LocationFix)> = fixes
        .iter()
        .filter_map(|f| f.tst_epoch.map(|t| (t, f)))
        .collect();
    timed.sort_by_key(|(t, _)| *t);
    let today = now_epoch / 86_400;
    let mut today_mi = 0.0;
    let mut total_mi = 0.0;
    for pair in timed.windows(2) {
        let (t1, a) = pair[0];
        let (t2, b) = pair[1];
        let _ = t1;
        let d = haversine_mi(a.lat, a.lon, b.lat, b.lon);
        total_mi += d;
        if t2 / 86_400 == today {
            today_mi += d;
        }
    }
    (today_mi, total_mi)
}

pub fn compass16(deg: f64) -> &'static str {
    let dirs = [
        "N", "NNE", "NE", "ENE", "E", "ESE", "SE", "SSE", "S", "SSW", "SW", "WSW", "W", "WNW",
        "NW", "NNW",
    ];
    let idx = ((((deg % 360.0) + 360.0) % 360.0) / 22.5).round() as usize % 16;
    dirs[idx]
}

pub fn driving_label(fix: &LocationFix, age_secs: Option<u64>) -> Option<String> {
    let speed = fix.speed_mps?;
    let age = age_secs?;
    if age > 120 || speed < 3.0 {
        return None;
    }
    let mph = speed * 2.23694;
    match fix.course_deg {
        Some(c) => Some(format!("Driving {mph:.0} mph {}", compass16(c))),
        None => Some(format!("Driving {mph:.0} mph")),
    }
}

pub fn checkin_filename(timestamp: &str) -> String {
    let sanitized: String = timestamp
        .chars()
        .map(|c| if c == ':' || c == '/' { '-' } else { c })
        .collect();
    format!("{sanitized}.md")
}

pub fn render_checkin_md(timestamp: &str, text: &str, fix: Option<&LocationFix>) -> String {
    let loc = match fix {
        Some(f) => format!("Location: {}, {} ({})\n", f.lat, f.lon, f.time),
        None => "Location: unknown\n".to_string(),
    };
    format!("# Check-in {timestamp}\n\n{text}\n\n{loc}")
}

pub fn valid_geofence(cfg: &PhonekitConfig) -> Option<(f64, f64, u64)> {
    match (cfg.geofence_lat, cfg.geofence_lon) {
        (Some(lat), Some(lon))
            if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) =>
        {
            Some((lat, lon, cfg.geofence_radius_m.unwrap_or(500)))
        }
        _ => None,
    }
}

pub fn geofence_transition(
    prev: &LocationFix,
    cur: &LocationFix,
    center_lat: f64,
    center_lon: f64,
    radius_m: u64,
) -> Option<&'static str> {
    let radius_mi = radius_m as f64 / 1609.344;
    let was_inside = haversine_mi(prev.lat, prev.lon, center_lat, center_lon) <= radius_mi;
    let is_inside = haversine_mi(cur.lat, cur.lon, center_lat, center_lon) <= radius_mi;
    match (was_inside, is_inside) {
        (false, true) => Some("geofence-arrived"),
        (true, false) => Some("geofence-left"),
        _ => None,
    }
}

/// Watch-loop poll interval: stretch when discharging low (boondocking).
pub fn duty_poll_secs(battery: Option<&BatteryReading>) -> u64 {
    match battery {
        Some(b) if b.status == ChargeStatus::Discharging && b.percentage < 20 => 120,
        Some(b) if b.status == ChargeStatus::Discharging && b.percentage < 50 => 60,
        _ => 20,
    }
}

/// At critical battery, skip hourly log writes (probe read still happens
/// so alerts keep working).
pub fn duty_skip_logs(battery: &BatteryReading) -> bool {
    battery.status == ChargeStatus::Discharging && battery.percentage < 20
}

pub fn parse_battery_levels(text: &str) -> Vec<u8> {
    let mut levels = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.split("level=").nth(1) {
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = digits.parse::<u8>() {
                levels.push(n);
            }
        }
    }
    levels
}

pub fn render_battery_sparkline(levels: &[u8], width: u32, height: u32) -> String {
    if levels.len() < 2 {
        return String::new();
    }
    let recent = &levels[levels.len().saturating_sub(48)..];
    let mut points = String::new();
    for (i, level) in recent.iter().enumerate() {
        let x = i as f64 * width as f64 / (recent.len() - 1) as f64;
        let y = height as f64 - (*level as f64 / 100.0) * height as f64;
        points.push_str(&format!("{x:.0},{y:.0} "));
    }
    format!(
        "<svg viewBox=\"0 0 {width} {height}\" width=\"100%\" height=\"{height}\" role=\"img\" aria-label=\"battery trend\"><polyline fill=\"none\" stroke=\"#8ab4ff\" stroke-width=\"2\" points=\"{}\"/></svg>",
        points.trim_end()
    )
}

const MAP_PAGE_TEMPLATE: &str = r#"<!DOCTYPE html>
<html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>phonekit map</title>
<style>body{font-family:system-ui,sans-serif;background:#111;color:#eee;margin:0;padding:1rem} a{color:#8ab4ff} #map{position:relative;height:72vh;overflow:hidden;background:#222;border-radius:8px;touch-action:none;cursor:grab} #map:active{cursor:grabbing} #map img{position:absolute;width:256px;height:256px} .marker{position:absolute;width:14px;height:14px;background:#e33;border:2px solid #fff;border-radius:50%;box-shadow:0 0 4px #0008} .bar{display:flex;gap:.5rem;align-items:center;margin:.75rem 0} button{padding:.4rem .8rem;background:#222;color:#eee;border:1px solid #444;border-radius:4px}</style>
</head><body>
<h1>phonekit map</h1>
<div class="bar"><button id="recenter" type="button">Recenter on phone</button><button id="zoomin" type="button">+</button><button id="zoomout" type="button">−</button><span id="zlabel"></span><a href="/">← status</a></div>
<div id="map"></div>
<p><small>Tiles served by phonekit (cache/mbtiles on the phone). Map © OpenStreetMap contributors.</small></p>
<script>
const TILE=256;
let fixLat=__LAT__, fixLon=__LON__;
let zoom=(fixLat===null?11:15);
let centerLat=(fixLat===null?20:fixLat), centerLon=(fixLon===null?0:fixLon);
function project(lat,lon,z){const n=TILE*Math.pow(2,z);const x=(lon+180)/360*n;const r=lat*Math.PI/180;const y=(1-Math.log(Math.tan(r)+1/Math.cos(r))/Math.PI)/2*n;return [x,y];}
function unproject(x,y,z){const n=TILE*Math.pow(2,z);const lon=x/n*360-180;const lat=Math.atan(Math.sinh(Math.PI*(1-2*y/n)))*180/Math.PI;return [lat,lon];}
function render(){
  const el=document.getElementById('map');
  const w=el.clientWidth, h=el.clientHeight;
  const [cx,cy]=project(centerLat,centerLon,zoom);
  const tlx=cx-w/2, tly=cy-h/2;
  const x0=Math.floor(tlx/TILE), x1=Math.floor((tlx+w)/TILE);
  const y0=Math.floor(tly/TILE), y1=Math.floor((tly+h)/TILE);
  const max=Math.pow(2,zoom);
  let html='';
  for(let ty=y0;ty<=y1;ty++){for(let tx=x0;tx<=x1;tx++){
    if(tx<0||ty<0||tx>=max||ty>=max) continue;
    html+='<img alt="" src="/tile/'+zoom+'/'+tx+'/'+ty+'.png" style="left:'+(tx*TILE-tlx)+'px;top:'+(ty*TILE-tly)+'px">';
  }}
  if(fixLat!==null){const [fx,fy]=project(fixLat,fixLon,zoom);html+='<div class="marker" style="left:'+(fx-tlx-7)+'px;top:'+(fy-tly-7)+'px"></div>';}
  el.innerHTML=html;
  document.getElementById('zlabel').textContent='zoom '+zoom;
}
const el=document.getElementById('map');
let drag=null;
el.addEventListener('pointerdown',e=>{drag={x:e.clientX,y:e.clientY,cx:centerLat,cy:centerLon};el.setPointerCapture(e.pointerId);});
el.addEventListener('pointermove',e=>{
  if(!drag) return;
  const n=TILE*Math.pow(2,zoom);
  const [wx,wy]=project(drag.cx,drag.cy,zoom);
  const [lat,lon]=unproject(wx-(e.clientX-drag.x),wy-(e.clientY-drag.y),zoom);
  centerLat=Math.max(-85,Math.min(85,lat)); centerLon=lon; render();
});
el.addEventListener('pointerup',()=>{drag=null;});
el.addEventListener('wheel',e=>{e.preventDefault();zoom=Math.max(10,Math.min(17,zoom+(e.deltaY<0?1:-1)));render();},{passive:false});
el.addEventListener('dblclick',()=>{zoom=Math.min(17,zoom+1);render();});
document.getElementById('zoomin').addEventListener('click',()=>{zoom=Math.min(17,zoom+1);render();});
document.getElementById('zoomout').addEventListener('click',()=>{zoom=Math.max(10,zoom-1);render();});
document.getElementById('recenter').addEventListener('click',()=>{
  fetch('/location.json').then(r=>r.ok?r.json():null).then(j=>{
    if(j&&typeof j.lat==='number'){fixLat=j.lat;fixLon=j.lon;centerLat=j.lat;centerLon=j.lon;render();}
  }).catch(()=>{});
});
window.addEventListener('resize',render);
render();
if(fixLat===null){
  fetch('/location.json').then(r=>r.ok?r.json():null).then(j=>{
    if(j&&typeof j.lat==='number'){fixLat=j.lat;fixLon=j.lon;centerLat=j.lat;centerLon=j.lon;zoom=15;render();}
  }).catch(()=>{});
}
</script>
</body></html>"#;

pub fn render_interactive_map_html(fix: Option<&LocationFix>) -> String {
    let (lat, lon) = match fix {
        Some(f) => (f.lat.to_string(), f.lon.to_string()),
        None => ("null".to_string(), "null".to_string()),
    };
    MAP_PAGE_TEMPLATE
        .replace("__LAT__", &lat)
        .replace("__LON__", &lon)
}

/// Stationary near-duplicates (within 100 ft) are not recorded: they add
/// GPS-jitter miles to the odometer and bloat the history file.
pub fn is_duplicate_fix(prev: &LocationFix, cur: &LocationFix) -> bool {
    haversine_mi(prev.lat, prev.lon, cur.lat, cur.lon) * 1609.344 < 30.48
}

pub fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn md_notes(paths: &[String]) -> Vec<String> {
    let mut notes: Vec<String> = paths
        .iter()
        .filter(|p| p.ends_with(".md"))
        .cloned()
        .collect();
    notes.sort();
    notes
}

fn href_for_note(path: &str) -> String {
    escape_html(&path.replace(' ', "%20"))
}

pub fn render_status_html(report: &StatusReport) -> String {
    let battery = match &report.battery {
        Some(b) => format!("{}% — {:?} · {:?}", b.percentage, b.status, b.health),
        None => "unavailable".to_string(),
    };
    let disk = match report.disk_use_pct {
        Some(pct) => format!("{pct}% used"),
        None => "unavailable".to_string(),
    };
    let mut notes_items = String::new();
    for note in &report.notes {
        notes_items.push_str(&format!(
            "<li><a href=\"/notes/{}\">{}</a></li>",
            href_for_note(note),
            escape_html(note)
        ));
    }
    if notes_items.is_empty() {
        notes_items.push_str("<li><em>no notes yet</em></li>");
    }
    let tail = escape_html(&report.battery_tail.join("\n"));
    let device = escape_html(&report.device_name);
    let updated = escape_html(&report.generated_at);
    let mut service_items = String::new();
    for svc in &report.services {
        let state = if svc.running { "up" } else { "DOWN" };
        service_items.push_str(&format!("<li>{}: {state}</li>", escape_html(&svc.name)));
    }
    if service_items.is_empty() {
        service_items.push_str("<li><em>unknown</em></li>");
    }
    let syncthing_line = match &report.syncthing {
        Some(s) => format!(
            "DCIM folder: {}/{} files, {} needed",
            s.local_files, s.global_files, s.need_files
        ),
        None => "unavailable".to_string(),
    };
    let thumb_line = format!("{} cached thumbnails", report.thumb_cache_files);
    let packs_line = if report.tile_packs.is_empty() {
        "Tile packs: none".to_string()
    } else {
        format!(
            "Tile packs: {}",
            report
                .tile_packs
                .iter()
                .map(|p| escape_html(p))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let driving_line = match &report.driving_label {
        Some(label) => format!("<p>{}</p>", escape_html(label)),
        None => String::new(),
    };
    let miles_line = format!(
        "<p>{:.1} mi driven today · {:.1} mi total</p>",
        report.today_miles, report.total_miles
    );
    let sparkline = render_battery_sparkline(&report.battery_levels, 640, 80);
    let audit_tail = escape_html(&report.audit_tail.join("\n"));
    let location_line = match &report.location {
        Some(fix) => {
            let when = match report.location_age_secs {
                Some(age) => format_age(age),
                None => {
                    if fix.time.is_empty() {
                        "time unknown".to_string()
                    } else {
                        fix.time.clone()
                    }
                }
            };
            format!("Location: {}, {} ({when})", fix.lat, fix.lon)
        }
        None => "Location: unavailable".to_string(),
    };
    let map_html = match &report.location {
        Some(fix) => render_map_html(fix),
        None => String::new(),
    };
    format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{device} status</title>\
         <style>body{{font-family:system-ui,sans-serif;background:#111;color:#eee;max-width:720px;margin:2rem auto;padding:0 1rem}}a{{color:#8ab4ff}}pre{{background:#1c1c1c;padding:1rem;overflow-x:auto}}.map{{position:relative;width:384px;height:384px;overflow:hidden;border-radius:8px;margin:.5rem 0}}.map img{{position:absolute;width:256px;height:256px}}.marker{{position:absolute;width:14px;height:14px;background:#e33;border:2px solid #fff;border-radius:50%;left:185px;top:185px;box-shadow:0 0 4px #0008}}</style>\
         </head><body><h1>{device} status</h1>\
         <p>Battery: {battery}</p><p>Disk: {disk}</p><p>Uptime: {}</p><p>Updated {updated}</p><p>{location_line}</p>{driving_line}{miles_line}{map_html}\
         <p><a href=\"/gallery\">Photo gallery</a> · <a href=\"/settings\">Settings</a></p><p>Syncthing {syncthing_line}</p><p>{thumb_line}</p><p>{packs_line}</p><h2>Services</h2><ul>{service_items}</ul><h2>Notes</h2><ul>{notes_items}</ul>\
         <h2>Recent actions</h2><pre>{audit_tail}</pre>{sparkline}<h2>Recent battery log</h2><pre>{tail}</pre></body></html>",
        format_uptime(report.uptime_secs)
    )
}

// TODO(testing/unit-restructure): these 25 tests bundle unrelated
// behaviours into multi-assert scenarios (e.g. config_and_form_parsing
// packs config + url_decode + parse_form + settings HTML into one
// test), so a failure does not localise, and names do not follow
// <thing>_<scenario>_<expected>. Split one behaviour per test as
// touched; do not delete coverage in the process.
// Also replace bare unwrap() with expect("why this cannot fail"):
// battery_line_uses_probe, run_once_syncs_only_after_quiet_period,
// gpx_last_point_parsing (all in this module).
#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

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

    #[test]
    fn format_battery_line_is_stable() {
        let reading = BatteryReading {
            percentage: 82,
            status: ChargeStatus::Charging,
            health: BatteryHealth::Good,
        };
        assert_eq!(
            format_battery_line(&reading, "2026-12-11T14:00:00+0000"),
            "2026-12-11T14:00:00+0000 level=82% status=Charging health=Good"
        );
    }

    struct FakeProbe;

    impl BatteryProbe for FakeProbe {
        fn read(&self) -> Result<BatteryReading, PhonekitError> {
            Ok(BatteryReading {
                percentage: 41,
                status: ChargeStatus::Discharging,
                health: BatteryHealth::Good,
            })
        }
    }

    #[test]
    fn battery_line_uses_probe() {
        let line = battery_line(&FakeProbe, "ts").unwrap();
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
        run_once(&mut state, &fake, root, with_new.clone(), t(100)).unwrap();
        run_once(&mut state, &fake, root, with_new.clone(), t(200)).unwrap();
        assert_eq!(fake.calls.borrow().len(), 1);
        assert_eq!(fake.calls.borrow()[0], vec![PathBuf::from("b.jpg")]);
    }

    #[test]
    fn format_uptime_cases() {
        assert_eq!(format_uptime(0), "0m");
        assert_eq!(format_uptime(3661), "1h 1m");
        assert_eq!(format_uptime(90_061), "1d 1h 1m");
    }

    #[test]
    fn battery_json_and_rename_target() {
        let reading = BatteryReading {
            percentage: 44,
            status: ChargeStatus::Discharging,
            health: BatteryHealth::Good,
        };
        assert_eq!(
            render_battery_json(&reading),
            "{\"percentage\":44,\"status\":\"Discharging\",\"health\":\"Good\"}"
        );
        let mut taken = std::collections::HashSet::new();
        assert_eq!(
            rename_target("2025:07:23 12:44:25", "JPG", &mut taken),
            "20250723_124425.jpg"
        );
        assert_eq!(
            rename_target("2025:07:23 12:44:25", "jpg", &mut taken),
            "20250723_124425_2.jpg"
        );
    }

    #[test]
    fn dedupe_groups_filter_and_format() {
        let map: HashMap<String, Vec<String>> = HashMap::from([
            (
                "aaaabbbbcccc".to_string(),
                vec!["x.jpg".to_string(), "y.jpg".to_string()],
            ),
            ("unique".to_string(), vec!["z.jpg".to_string()]),
        ]);
        let groups = dedupe_groups(&map);
        assert_eq!(groups.len(), 1);
        let report = format_dedupe_report(&groups);
        assert!(report.starts_with("1 duplicate group(s)"));
        assert!(report.contains("x.jpg"));
        assert_eq!(format_dedupe_report(&[]), "no duplicates found");
    }

    #[test]
    fn gallery_and_bwtest_formatting() {
        let html = render_gallery_html(&["Camera/a b.jpg".to_string()]);
        assert!(html.contains("/thumb/Camera/a%20b.jpg"));
        assert!(html.contains("/img/Camera/a%20b.jpg"));
        assert_eq!(
            format_bwtest_line("ts", 5_000_000, 2.5),
            "ts bytes=5000000 secs=2.50 mbps=2.00"
        );
        assert_eq!(
            format_bwtest_line("ts", 100, 0.0),
            "ts bytes=100 secs=0.00 mbps=0.00"
        );
    }

    #[test]
    fn gpx_last_point_parsing() {
        let gpx = "<gpx><trk><trkseg>\
            <trkpt lat=\"1.5\" lon=\"2.5\"><time>2026-01-01T00:00:00Z</time></trkpt>\
            <trkpt lat=\"51.5074\" lon=\"-0.1278\"><time>2026-12-12T00:00:00Z</time></trkpt>\
            </trkseg></trk></gpx>";
        let fix = parse_last_gpx_point(gpx).unwrap();
        assert_eq!(fix.lat, 51.5074);
        assert_eq!(fix.lon, -0.1278);
        assert_eq!(fix.time, "2026-12-12T00:00:00Z");
        assert!(render_location_json(&fix).contains("\"lat\":51.5074"));
        assert!(parse_last_gpx_point("<gpx></gpx>").is_none());
        // GPX time now yields an epoch, so age/newest-source logic can
        // compare GPX fixes against OwnTracks tst values (both are
        // 2026-12-12T00:00:00Z here).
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
    fn termux_location_parsing_variants_and_garbage() {
        // Canonical Termux:API shape, epoch-millis time.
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
        // Short aliases + epoch-seconds time.
        let fix = parse_termux_location("{\"lat\":1.5,\"lon\":2.5,\"time\":1797061573}")
            .expect("alias payload");
        assert_eq!((fix.lat, fix.lon), (1.5, 2.5));
        assert_eq!(fix.tst_epoch, Some(1_797_061_573));
        // ISO string time.
        let fix = parse_termux_location(
            "{\"latitude\":1.5,\"longitude\":2.5,\"time\":\"2026-12-12T07:46:13Z\"}",
        )
        .expect("iso payload");
        assert_eq!(fix.tst_epoch, Some(1_797_061_573));
        // Garbage, empty, out-of-range, and the Termux:API-missing notice.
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
        let fix = |lat: f64, tst: Option<u64>| LocationFix {
            lat,
            lon: 0.0,
            time: String::new(),
            tst_epoch: tst,
            speed_mps: None,
            course_deg: None,
        };
        // Fresher GPX beats stale replayed OwnTracks fix.
        let picked = newest_fix(Some(fix(1.0, Some(100))), Some(fix(2.0, Some(200))));
        assert_eq!(picked.map(|f| f.lat), Some(2.0));
        // Newer OwnTracks beats older GPX.
        let picked = newest_fix(Some(fix(1.0, Some(300))), Some(fix(2.0, Some(200))));
        assert_eq!(picked.map(|f| f.lat), Some(1.0));
        // Tie: live source wins.
        let picked = newest_fix(Some(fix(1.0, Some(200))), Some(fix(2.0, Some(200))));
        assert_eq!(picked.map(|f| f.lat), Some(1.0));
        // Timestamped beats untimestamped, whichever side it is on.
        let picked = newest_fix(Some(fix(1.0, None)), Some(fix(2.0, Some(1))));
        assert_eq!(picked.map(|f| f.lat), Some(2.0));
        assert_eq!(newest_fix(None, None), None);
        assert_eq!(
            newest_fix(Some(fix(1.0, Some(1))), None).map(|f| f.lat),
            Some(1.0)
        );
        assert_eq!(
            newest_fix(None, Some(fix(2.0, Some(1)))).map(|f| f.lat),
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
    fn trip_driving_and_checkin() {
        let f = |lat, lon, tst, vel, cog| LocationFix {
            lat,
            lon,
            time: String::new(),
            tst_epoch: Some(tst),
            speed_mps: vel,
            course_deg: cog,
        };
        let fixes = vec![f(0.0, 0.0, 0, None, None), f(0.0, 1.0, 100, None, None)];
        let (today, total) = trip_miles(&fixes, 200);
        assert!((today - 69.09).abs() < 0.1);
        assert!((total - 69.09).abs() < 0.1);
        assert_eq!(
            driving_label(&f(0.0, 0.0, 0, Some(27.0), Some(90.0)), Some(30)).as_deref(),
            Some("Driving 60 mph E")
        );
        assert_eq!(
            driving_label(&f(0.0, 0.0, 0, Some(27.0), Some(90.0)), Some(300)),
            None
        );
        assert!(checkin_filename("2026-12-12T02:00:00-0500")
            .chars()
            .all(|c| c != ':'));
        let md = render_checkin_md("ts", "hello stop", Some(&f(1.5, 2.5, 0, None, None)));
        assert!(md.contains("Location: 1.5, 2.5"));
        assert!(is_duplicate_fix(
            &f(0.0, 0.0, 0, None, None),
            &f(0.0, 0.00001, 0, None, None)
        ));
        assert!(!is_duplicate_fix(
            &f(0.0, 0.0, 0, None, None),
            &f(0.0, 0.001, 0, None, None)
        ));
    }

    #[test]
    fn geofence_duty_and_sparkline() {
        let at = |lat, lon| LocationFix {
            lat,
            lon,
            time: String::new(),
            tst_epoch: None,
            speed_mps: None,
            course_deg: None,
        };
        assert_eq!(
            geofence_transition(&at(35.0, -79.3), &at(34.49, -79.31), 34.49, -79.31, 1000),
            Some("geofence-arrived")
        );
        assert_eq!(
            geofence_transition(&at(34.49, -79.31), &at(35.0, -79.3), 34.49, -79.31, 1000),
            Some("geofence-left")
        );
        assert_eq!(
            geofence_transition(&at(34.49, -79.31), &at(34.491, -79.31), 34.49, -79.31, 1000),
            None
        );
        let discharging_low = BatteryReading {
            percentage: 10,
            status: ChargeStatus::Discharging,
            health: BatteryHealth::Good,
        };
        assert_eq!(duty_poll_secs(Some(&discharging_low)), 120);
        assert!(duty_skip_logs(&discharging_low));
        assert_eq!(
            parse_battery_levels("x level=44% y\nlevel=88%"),
            vec![44, 88]
        );
        let svg = render_battery_sparkline(&[0, 50, 100], 100, 40);
        assert!(svg.contains("0,40 50,20 100,0"));
    }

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
    fn config_and_form_parsing() {
        let cfg =
            parse_config("device_name=Bob's Phone\nwatch_quiet_secs=30\ntile_fetch_enabled=off\n");
        assert_eq!(cfg.device_name.as_deref(), Some("Bob's Phone"));
        assert_eq!(cfg.watch_quiet_secs, Some(30));
        assert!(!cfg.tile_fetch_enabled);
        let mac_cfg = parse_config(
            "mac_host=u@1.2.3.4\nmac_key=/keys/id\nmac_backup_dir=/tmp/bk\nserve_addr=127.0.0.1:9000\n",
        );
        assert_eq!(mac_cfg.mac_host.as_deref(), Some("u@1.2.3.4"));
        assert_eq!(mac_cfg.mac_key.as_deref(), Some("/keys/id"));
        assert_eq!(mac_cfg.mac_backup_dir.as_deref(), Some("/tmp/bk"));
        assert_eq!(mac_cfg.serve_addr.as_deref(), Some("127.0.0.1:9000"));
        assert_eq!(valid_quiet_secs(0), 5);
        assert_eq!(valid_quiet_secs(99999), 3600);
        assert_eq!(valid_quiet_secs(60), 60);
        assert_eq!(url_decode("a+b%26c%20d"), "a b&c d");
        assert_eq!(
            parse_form("device_name=A+B&watch_quiet_secs=45"),
            vec![
                ("device_name".to_string(), "A B".to_string()),
                ("watch_quiet_secs".to_string(), "45".to_string()),
            ]
        );
        let html = render_settings_html(&cfg, true);
        assert!(html.contains("Saved ✓"));
        assert!(html.contains("value=\"Bob&#39;s Phone\"") || html.contains("Bob's Phone"));
    }

    #[test]
    fn map_tile_and_render() {
        assert_eq!(map_tile(0.0, 0.0, 14), (8192, 8192, 0.0, 0.0));
        let fix = LocationFix {
            lat: 34.4995,
            lon: -79.3095,
            time: "t".to_string(),
            tst_epoch: None,
            speed_mps: None,
            course_deg: None,
        };
        let html = render_map_html(&fix);
        assert!(html.contains("/tile/15/"));
        assert!(!html.contains("tile.openstreetmap.org"));
        assert!(valid_tile(15, 9165, 13033));
        assert!(valid_tile(0, 0, 0));
        assert!(!valid_tile(15, 32768, 0));
        assert!(!valid_tile(20, 0, 0));
        assert!(html.contains("class=\"marker\""));
        assert!(html.contains("OpenStreetMap"));
        assert!(html.contains("href=\"/map\""));
    }

    #[test]
    fn interactive_map_page() {
        let fix = LocationFix {
            lat: 34.4995,
            lon: -79.3095,
            time: "t".to_string(),
            tst_epoch: None,
            speed_mps: None,
            course_deg: None,
        };
        let page = render_interactive_map_html(Some(&fix));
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

    #[test]
    fn battery_alert_transitions() {
        let mk = |percentage, status| BatteryReading {
            percentage,
            status,
            health: BatteryHealth::Good,
        };
        assert_eq!(
            battery_alert(
                &mk(25, ChargeStatus::Discharging),
                &mk(19, ChargeStatus::Discharging)
            ),
            Some("low-battery")
        );
        assert_eq!(
            battery_alert(
                &mk(19, ChargeStatus::Discharging),
                &mk(10, ChargeStatus::Discharging)
            ),
            None
        );
        assert_eq!(
            battery_alert(
                &mk(99, ChargeStatus::Charging),
                &mk(100, ChargeStatus::Full)
            ),
            Some("charged-full")
        );
        assert_eq!(
            battery_alert(&mk(100, ChargeStatus::Full), &mk(100, ChargeStatus::Full)),
            None
        );
    }

    #[test]
    fn netinfo_and_storage_formatting() {
        assert_eq!(format_netinfo_line("ts", &[]), "ts addrs=none");
        assert_eq!(
            format_netinfo_line("ts", &[("wlan0".to_string(), "192.168.1.5".to_string())]),
            "ts addrs=wlan0:192.168.1.5"
        );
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
    fn status_html_escapes_note_names() {
        let report = StatusReport {
            battery: Some(BatteryReading {
                percentage: 44,
                status: ChargeStatus::Discharging,
                health: BatteryHealth::Good,
            }),
            disk_use_pct: Some(80),
            uptime_secs: 3661,
            generated_at: "2026-12-11T00:00:00".to_string(),
            services: vec![],
            syncthing: None,
            thumb_cache_files: 0,
            tile_packs: vec![],
            today_miles: 0.0,
            total_miles: 0.0,
            driving_label: None,
            audit_tail: vec![],
            battery_levels: vec![],
            device_name: "josephs-s25".to_string(),
            location: None,
            location_age_secs: None,
            notes: vec!["<script>.md".to_string()],
            battery_tail: vec![],
        };
        let html = render_status_html(&report);
        assert!(html.contains("&lt;script&gt;.md"));
        assert!(!html.contains("<script>.md"));
        assert!(html.contains("44%"));
        assert!(html.contains("<title>josephs-s25 status</title>"));
    }

    #[test]
    fn status_json_text_and_quarantine_plan() {
        let report = StatusReport {
            battery: Some(BatteryReading {
                percentage: 44,
                status: ChargeStatus::Discharging,
                health: BatteryHealth::Good,
            }),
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
        };
        let json = render_status_json(&report);
        assert!(json.contains("\"thumb_cache_files\":273"));
        assert!(json.contains("\"tile_packs\":[\"test.mbtiles\"]"));
        assert!(json.contains("\"today_miles\":12.3"));
        assert!(json.contains("\"battery_levels\":[44,88]"));
        assert!(json.contains("\"device_name\":\"josephs-s25\""));
        assert!(json.contains("\"location_age_secs\":300"));
        assert_eq!(format_age(30), "30s ago");
        assert_eq!(format_age(300), "5m ago");
        assert_eq!(format_age(7200), "2h ago");
        assert!(json.contains("\"running\":true"));
        let text = render_status_text(&report);
        assert!(text.contains("service sshd: up"));
        assert!(text.contains("syncthing DCIM: 270/273, 3 needed"));
        assert!(text.contains("driven today: 12.3 mi"));
        assert!(text.contains("Driving 60 mph E"));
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
}
