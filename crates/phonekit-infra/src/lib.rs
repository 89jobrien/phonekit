//! phonekit infrastructure adapters.
//!
//! One adapter per external system is the target shape; today this
//! single file holds ~10 of them (~1,500 lines). Split, behaviour-
//! neutral, into sibling modules (directory style, one per system):
//! - rsync: RsyncPhotoSync + rsync_to_mac (+ mac host/key/dest here)
//! - termux: TermuxBatteryProbe (battery), clipboard get/set
//! - exif: extract_exif (kamadak-exif behind ExifExtractor port)
//! - scan/fs: scan, append_line, hashing, quarantine moves, rotation
//! - http: serve + handle_stream (see http/mod.rs stub)
//! - config_store: read_config/write_config TOML+legacy (see stub)
//! - tiles: mbtiles lookup, tile cache/fetch, content-type sniffing
//! - location: latest_location (OwnTracks file + GPX tail), history
//! - ops: git_backup, ship_logs, bwtest, make_qr_png, storage_rows
//! - status: gather_status probe collection (assembly moves to
//!   domain services::StatusAssembler; raw collection stays here)
//!
//! TODO(solid/di): adapters must take configuration via constructor,
//! not re-read files/env per call. Today `mac_host()`/`mac_key()`/
//! `serve_addr()` call `read_config()` on every use (59 `home()` /
//! `read_config()` call sites in this file) and `RsyncPhotoSync` is a
//! unit struct reaching global state inside `sync()`. Target:
//! `RsyncPhotoSync::new(mac_host, mac_key, dest)` built once in the
//! composition root (crates/phonekit/src/main.rs). Blocked-by
//! relationship: conformance live tests for PhotoSync need this first.
//!
//! TODO(solid/config-errors): `read_config` silently falls back to
//! legacy/default when the TOML file exists but fails to parse — a
//! broken config is invisible. Surface the parse error (log to
//! audit.log at minimum) when the ConfigStore port lands.
pub mod config_store;
pub mod http;
pub mod location_store;

use phonekit_domain::{
    BatteryHealth, BatteryProbe, BatteryReading, ChargeStatus, PhonekitError, PhotoSync, Snapshot,
};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

const DEFAULT_MAC_HOST: &str = "user@mac.example";
const DEFAULT_MAC_BACKUP_DIR: &str = "/path/to/mac-backup";

fn mac_host() -> String {
    read_config()
        .mac_host
        .unwrap_or_else(|| DEFAULT_MAC_HOST.to_string())
}

fn mac_key() -> String {
    read_config()
        .mac_key
        .unwrap_or_else(|| home().join(".ssh/id_ed25519").display().to_string())
}

fn mac_backup_dir() -> String {
    read_config()
        .mac_backup_dir
        .unwrap_or_else(|| DEFAULT_MAC_BACKUP_DIR.to_string())
}

fn serve_addr() -> String {
    read_config()
        .serve_addr
        .unwrap_or_else(|| DEFAULT_SERVE_ADDR.to_string())
}

fn photo_dest() -> String {
    format!("{}/phone-backup-files/", mac_backup_dir())
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/data/data/com.termux/files/home"))
}

pub fn timestamp() -> Result<String, PhonekitError> {
    let output = Command::new("date")
        .arg("+%Y-%m-%dT%H:%M:%S%z")
        .output()
        .map_err(|e| PhonekitError::Io(format!("date: {e}")))?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Recursive snapshot of files under `root`: path -> (size, modified).
/// Polling-based because inotify over Android FUSE storage is unreliable.
pub fn scan(root: &Path) -> Snapshot {
    let mut snap = Snapshot::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                snap.insert(path, (meta.len(), modified));
            }
        }
    }
    snap
}

pub fn append_line(path: &Path, line: &str) -> Result<(), PhonekitError> {
    use std::fs::OpenOptions;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| PhonekitError::Io(format!("open {}: {e}", path.display())))?;
    writeln!(file, "{line}")
        .map_err(|e| PhonekitError::Io(format!("write {}: {e}", path.display())))
}

pub struct TermuxBatteryProbe;

impl BatteryProbe for TermuxBatteryProbe {
    fn read(&self) -> Result<BatteryReading, PhonekitError> {
        let output = Command::new("termux-battery-status")
            .output()
            .map_err(|e| PhonekitError::Probe(format!("spawn termux-battery-status: {e}")))?;
        if !output.status.success() {
            return Err(PhonekitError::Probe(format!(
                "termux-battery-status exited with {}",
                output.status
            )));
        }
        let value: serde_json::Value = serde_json::from_slice(&output.stdout)
            .map_err(|e| PhonekitError::Probe(format!("parse battery json: {e}")))?;
        let percentage = value["percentage"]
            .as_u64()
            .ok_or_else(|| PhonekitError::Probe("battery json missing percentage".to_string()))?;
        let status = match value["status"].as_str().map(str::to_uppercase).as_deref() {
            Some("CHARGING") => ChargeStatus::Charging,
            Some("DISCHARGING") => ChargeStatus::Discharging,
            Some("FULL") => ChargeStatus::Full,
            _ => ChargeStatus::Unknown,
        };
        let health = match value["health"].as_str().map(str::to_uppercase).as_deref() {
            Some("GOOD") => BatteryHealth::Good,
            Some("OVERHEAT") => BatteryHealth::Overheat,
            Some("DEAD") => BatteryHealth::Dead,
            _ => BatteryHealth::Unknown,
        };
        Ok(BatteryReading {
            percentage: u8::try_from(percentage).unwrap_or(100),
            status,
            health,
        })
    }
}

/// Polls Termux:API for one fresh fix and stores the raw JSON to
/// `~/termux-location-last.json` (read back by `latest_location`).
/// This is the fallback that does not depend on the OwnTracks app:
/// when OwnTracks' background service replays a cached 02:46 fix
/// (2026-12-12 incident), a fresh poll here still advances coords.
/// Bounded by `timeout 60` so a GPS provider that never answers
/// cannot stall the watch loop. Fails (Probe) when the Termux:API
/// app is not installed — its CLI prints a notice and exits 0, which
/// the parser rejects.
pub fn poll_termux_location(provider: &str) -> Result<phonekit_domain::LocationFix, PhonekitError> {
    let output = Command::new("timeout")
        .args(["60", "termux-location", "-p", provider, "-r", "once"])
        .output()
        .map_err(|e| PhonekitError::Probe(format!("spawn termux-location: {e}")))?;
    let raw = String::from_utf8_lossy(&output.stdout).to_string();
    let fix = phonekit_domain::parse_termux_location(&raw).ok_or_else(|| {
        PhonekitError::Probe(format!(
            "termux-location: no fix (exit {}, out: {})",
            output.status,
            raw.trim().chars().take(80).collect::<String>()
        ))
    })?;
    std::fs::write(home().join("termux-location-last.json"), &raw)
        .map_err(|e| PhonekitError::Io(format!("write termux-location-last.json: {e}")))?;
    Ok(fix)
}

pub struct RsyncPhotoSync;

/// rsync `files` (relative to `root`) to `dest` on the Mac over tailnet SSH.
pub fn rsync_to_mac(root: &Path, files: &[PathBuf], dest: &str) -> Result<(), PhonekitError> {
    let mut list = String::new();
    for f in files {
        let rel = f.strip_prefix(root).unwrap_or(f);
        list.push_str(&format!("{}\n", rel.display()));
    }
    let source = format!("{}/", root.display());
    let mut child = Command::new("rsync")
        .args([
            "-a",
            "--files-from=-",
            "-e",
            &format!("ssh -i {} -o IdentitiesOnly=yes", mac_key()),
            &source,
            &format!("{}:{dest}", mac_host()),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| PhonekitError::Sync(format!("spawn rsync: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(list.as_bytes());
    }
    let status = child
        .wait()
        .map_err(|e| PhonekitError::Sync(format!("wait rsync: {e}")))?;
    if !status.success() {
        return Err(PhonekitError::Sync(format!(
            "rsync exited with {status} for {} file(s)",
            files.len()
        )));
    }
    Ok(())
}

impl PhotoSync for RsyncPhotoSync {
    fn sync(&self, root: &Path, files: &[PathBuf]) -> Result<(), PhonekitError> {
        rsync_to_mac(root, files, &photo_dest())
    }
}

pub fn dcim_dir() -> PathBuf {
    home().join("storage").join("shared").join("DCIM")
}

pub fn notes_dir() -> PathBuf {
    home().join("storage").join("shared").join("Notes")
}

pub fn extract_exif(path: &Path) -> phonekit_domain::ExifInfo {
    let mut info = phonekit_domain::ExifInfo::empty();
    let Ok(file) = std::fs::File::open(path) else {
        return info;
    };
    let mut buffered = std::io::BufReader::new(file);
    let Ok(exif) = exif::Reader::new().read_from_container(&mut buffered) else {
        return info;
    };
    info.datetime_original = exif
        .get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)
        .and_then(|f| match &f.value {
            exif::Value::Ascii(v) => v
                .first()
                .map(|b| String::from_utf8_lossy(b).trim().to_string())
                .filter(|s| !s.is_empty()),
            _ => None,
        });
    let dim = |tag| {
        exif.get_field(tag, exif::In::PRIMARY)
            .and_then(|f| match &f.value {
                exif::Value::Long(v) => v.first().copied(),
                exif::Value::Short(v) => v.first().map(|x| u32::from(*x)),
                _ => None,
            })
    };
    info.width = dim(exif::Tag::PixelXDimension);
    info.height = dim(exif::Tag::PixelYDimension);
    info
}

/// Port adapter for `phonekit_domain::ExifExtractor`.
pub struct KamadakExifExtractor;

impl phonekit_domain::ExifExtractor for KamadakExifExtractor {
    fn extract(&self, path: &Path) -> phonekit_domain::ExifInfo {
        extract_exif(path)
    }
}

pub fn net_addrs() -> Vec<(String, String)> {
    // `ip` needs netlink (SELinux-denied for apps); ifconfig works.
    let Ok(output) = Command::new("ifconfig").output() else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut iface = String::new();
    let mut result = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("inet ") {
            if iface != "lo" {
                if let Some(ip) = rest.split_whitespace().next() {
                    let ip = ip.split('/').next().unwrap_or(ip);
                    result.push((iface.clone(), ip.to_string()));
                }
            }
        } else if let Some(name) = trimmed.split(':').next() {
            if !name.is_empty() && !name.contains(' ') {
                iface = name.to_string();
            }
        }
    }
    result
}

pub fn storage_rows() -> Vec<(String, u64)> {
    let shared = home().join("storage").join("shared");
    let mut rows = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&shared) {
        for entry in entries.flatten() {
            let path = entry.path();
            let kb = Command::new("du")
                .args(["-sk", &path.to_string_lossy()])
                .output()
                .ok()
                .and_then(|o| {
                    String::from_utf8_lossy(&o.stdout)
                        .split_whitespace()
                        .next()?
                        .parse::<u64>()
                        .ok()
                })
                .unwrap_or(0);
            rows.push((entry.file_name().to_string_lossy().to_string(), kb));
        }
    }
    rows
}

/// Alerts land in the synced notes vault (`.alerts/`) so they surface on the
/// Mac without extra plumbing.
pub fn write_alert(kind: &str, detail: &str) -> Result<(), PhonekitError> {
    let dir = notes_dir().join(".alerts");
    std::fs::create_dir_all(&dir).map_err(|e| PhonekitError::Io(format!("mkdir alerts: {e}")))?;
    let secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = dir.join(format!("{kind}-{secs}.txt"));
    std::fs::write(&path, format!("{detail}\n"))
        .map_err(|e| PhonekitError::Io(format!("write alert: {e}")))?;
    Ok(())
}

const DEFAULT_SERVE_ADDR: &str = "127.0.0.1:8399";

fn disk_use_pct() -> Option<u8> {
    let output = Command::new("df").arg("-P").arg(home()).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text.lines().nth(1)?;
    let field = line.split_whitespace().nth(4)?;
    field.trim_end_matches('%').parse().ok()
}

fn uptime_secs() -> u64 {
    // /proc/uptime is SELinux-denied for untrusted_app; use the command.
    Command::new("uptime")
        .output()
        .ok()
        .map(|o| phonekit_domain::parse_uptime_output(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or(0)
}

fn battery_tail() -> Vec<String> {
    let Ok(content) = std::fs::read_to_string(home().join("battery.log")) else {
        return Vec::new();
    };
    let lines: Vec<String> = content.lines().map(str::to_string).collect();
    let start = lines.len().saturating_sub(3);
    lines[start..].to_vec()
}

fn list_relative_files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.metadata().map(|m| m.is_dir()).unwrap_or(false) {
                stack.push(path);
            } else if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.display().to_string());
            }
        }
    }
    out
}

fn service_states() -> Vec<phonekit_domain::ServiceState> {
    let svdir = home()
        .parent()
        .map(|p| p.join("usr/var/service"))
        .unwrap_or_else(|| PathBuf::from("/data/data/com.termux/files/usr/var/service"));
    let names = [
        "sshd",
        "crond",
        "syncthing",
        "phonekit-watch",
        "phonekit-serve",
    ];
    let Ok(output) = Command::new("sv")
        .env("SVDIR", &svdir)
        .arg("status")
        .args(names)
        .output()
    else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut states = Vec::new();
    for line in text.lines() {
        let running = line.starts_with("run:");
        if let Some(name) = line.split(": ").nth(1).and_then(|r| r.split(':').next()) {
            states.push(phonekit_domain::ServiceState {
                name: name.trim().to_string(),
                running,
            });
        }
    }
    states
}

fn syncthing_state() -> Option<phonekit_domain::SyncthingState> {
    let config = std::fs::read_to_string(home().join(".syncthing/config.xml")).ok()?;
    let start = config.find("<apikey>")? + "<apikey>".len();
    let end = config[start..].find("</apikey>")? + start;
    let key = &config[start..end];
    let output = Command::new("curl")
        .args([
            "-s",
            "-H",
            &format!("X-API-Key: {key}"),
            "http://127.0.0.1:8384/rest/db/status?folder=phone-dcim",
        ])
        .output()
        .ok()?;
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    Some(phonekit_domain::SyncthingState {
        local_files: value["localFiles"].as_u64()?,
        global_files: value["globalFiles"].as_u64()?,
        need_files: value["needFiles"].as_u64()?,
    })
}

fn thumb_cache_files() -> usize {
    std::fs::read_dir(home().join("thumb-cache"))
        .map(|rd| rd.count())
        .unwrap_or(0)
}

#[derive(serde::Deserialize, Default)]
struct TomlGeofence {
    lat: Option<f64>,
    lon: Option<f64>,
    radius_m: Option<u64>,
}

#[derive(serde::Deserialize, Default)]
struct TomlConfig {
    device_name: Option<String>,
    watch_quiet_secs: Option<u64>,
    tile_fetch_enabled: Option<bool>,
    mac_host: Option<String>,
    mac_key: Option<String>,
    mac_backup_dir: Option<String>,
    serve_addr: Option<String>,
    geofence: Option<TomlGeofence>,
}

fn parse_toml_config(text: &str) -> Option<phonekit_domain::PhonekitConfig> {
    let parsed: TomlConfig = toml::from_str(text).ok()?;
    let geo = parsed.geofence.unwrap_or_default();
    Some(phonekit_domain::PhonekitConfig {
        device_name: parsed.device_name,
        watch_quiet_secs: parsed.watch_quiet_secs,
        tile_fetch_enabled: parsed.tile_fetch_enabled.unwrap_or(true),
        mac_host: parsed.mac_host,
        mac_key: parsed.mac_key,
        mac_backup_dir: parsed.mac_backup_dir,
        serve_addr: parsed.serve_addr,
        geofence_lat: geo.lat,
        geofence_lon: geo.lon,
        geofence_radius_m: geo.radius_m,
    })
}

pub fn read_config() -> phonekit_domain::PhonekitConfig {
    // TOML is canonical; legacy key=value .phonekit.conf is the fallback.
    if let Ok(text) = std::fs::read_to_string(home().join(".phonekit.toml")) {
        if let Some(cfg) = parse_toml_config(&text) {
            return cfg;
        }
    }
    match std::fs::read_to_string(home().join(".phonekit.conf")) {
        Ok(text) => phonekit_domain::parse_config(&text),
        Err(_) => phonekit_domain::PhonekitConfig::default(),
    }
}

fn toml_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

pub fn write_config(cfg: &phonekit_domain::PhonekitConfig) -> Result<(), PhonekitError> {
    let mut out = String::from(
        "# phonekit config — edits take effect on next page load, no restart needed.\n",
    );
    if let Some(name) = &cfg.device_name {
        out.push_str(&format!("device_name = \"{}\"\n", toml_escape(name)));
    }
    if let Some(q) = cfg.watch_quiet_secs {
        out.push_str(&format!("watch_quiet_secs = {q}\n"));
    }
    out.push_str(&format!(
        "tile_fetch_enabled = {}\n",
        cfg.tile_fetch_enabled
    ));
    if let Some(v) = &cfg.mac_host {
        out.push_str(&format!("mac_host = \"{}\"\n", toml_escape(v)));
    }
    if let Some(v) = &cfg.mac_key {
        out.push_str(&format!("mac_key = \"{}\"\n", toml_escape(v)));
    }
    if let Some(v) = &cfg.mac_backup_dir {
        out.push_str(&format!("mac_backup_dir = \"{}\"\n", toml_escape(v)));
    }
    if let Some(v) = &cfg.serve_addr {
        out.push_str(&format!("serve_addr = \"{}\"\n", toml_escape(v)));
    }
    if let (Some(lat), Some(lon)) = (cfg.geofence_lat, cfg.geofence_lon) {
        out.push_str(&format!("\n[geofence]\nlat = {lat}\nlon = {lon}\n"));
        if let Some(r) = cfg.geofence_radius_m {
            out.push_str(&format!("radius_m = {r}\n"));
        }
    }
    std::fs::write(home().join(".phonekit.toml"), out)
        .map_err(|e| PhonekitError::Io(format!("write config: {e}")))
}

fn device_name() -> String {
    // Config file wins so the display name can change without a rebuild:
    // $HOME/.phonekit.toml (or legacy .phonekit.conf) `device_name`.
    if let Some(name) = read_config().device_name {
        return name;
    }
    // Android leaves net.hostname unset on this device ("localhost");
    // fall back to the display name this phonekit is deployed as.
    let hn = Command::new("getprop")
        .arg("net.hostname")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if hn.is_empty() || hn == "localhost" {
        "My Phone".to_string()
    } else {
        hn
    }
}

fn battery_levels() -> Vec<u8> {
    phonekit_domain::parse_battery_levels(&read_tail_text(&home().join("battery.log"), 262_144))
}

pub fn gather_status() -> phonekit_domain::StatusReport {
    let location = latest_location();
    let location_age_secs = location.as_ref().and_then(|fix| fix.tst_epoch).map(|tst| {
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        now.saturating_sub(tst)
    });
    let history = load_history();
    let now_epoch = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (today_miles, total_miles) = phonekit_domain::trip_miles(&history, now_epoch);
    let driving_label = location
        .as_ref()
        .and_then(|fix| phonekit_domain::driving_label(fix, location_age_secs));
    phonekit_domain::StatusReport {
        battery: TermuxBatteryProbe.read().ok(),
        disk_use_pct: disk_use_pct(),
        uptime_secs: uptime_secs(),
        generated_at: timestamp().unwrap_or_default(),
        services: service_states(),
        syncthing: syncthing_state(),
        thumb_cache_files: thumb_cache_files(),
        tile_packs: tile_pack_names(),
        device_name: device_name(),
        location,
        location_age_secs,
        notes: phonekit_domain::md_notes(&list_relative_files(&notes_dir())),
        battery_tail: battery_tail(),
        today_miles,
        total_miles,
        driving_label,
        audit_tail: audit_tail(),
        battery_levels: battery_levels(),
    }
}

fn render_note(rel: &str) -> Option<String> {
    let root = notes_dir();
    let joined = root.join(rel);
    let canonical = joined.canonicalize().ok()?;
    let canonical_root = root.canonicalize().ok()?;
    if !canonical.starts_with(&canonical_root) {
        return None;
    }
    let md = std::fs::read_to_string(&canonical).ok()?;
    let mut body = String::new();
    pulldown_cmark::html::push_html(&mut body, pulldown_cmark::Parser::new(&md));
    Some(format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>body{{font-family:system-ui,sans-serif;background:#111;color:#eee;max-width:720px;margin:2rem auto;padding:0 1rem;line-height:1.5}}a{{color:#8ab4ff}}pre{{overflow-x:auto}}</style></head><body><p><a href=\"/\">← status</a></p>{body}</body></html>",
        phonekit_domain::escape_html(rel)
    ))
}

fn respond(
    stream: &mut std::net::TcpStream,
    code: u16,
    text: &str,
    content_type: &str,
    body: &str,
) {
    let response = format!(
        "HTTP/1.1 {code} {text}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
}

fn clipboard_file() -> PathBuf {
    home().join("clipboard.txt")
}

pub fn clipboard_get() -> Result<String, PhonekitError> {
    // Android silently drops clipboard reads/writes for background apps
    // (screen off / Termux not foreground), so fall back to a file store.
    let output = Command::new("termux-clipboard-get")
        .output()
        .map_err(|e| PhonekitError::Probe(format!("spawn termux-clipboard-get: {e}")))?;
    let from_clipboard = String::from_utf8_lossy(&output.stdout)
        .trim_end_matches('\n')
        .to_string();
    if !from_clipboard.is_empty() {
        return Ok(from_clipboard);
    }
    match std::fs::read_to_string(clipboard_file()) {
        Ok(contents) => Ok(contents.trim_end_matches('\n').to_string()),
        Err(_) => Ok(String::new()),
    }
}

pub fn clipboard_set(text: &str) -> Result<(), PhonekitError> {
    std::fs::write(clipboard_file(), text)
        .map_err(|e| PhonekitError::Io(format!("write clipboard file: {e}")))?;
    // Best effort: the real Android clipboard only sticks when Termux is
    // foreground; the file store above is authoritative.
    let _ = Command::new("termux-clipboard-set").arg(text).status();
    Ok(())
}

/// Incremental DCIM push (hook /sync): only files newer than the marker
/// written by the previous hook sync. First run pushes everything.
pub fn sync_all_now() -> Result<usize, PhonekitError> {
    let dcim = dcim_dir();
    let marker = home().join(".hook-sync-marker");
    let cutoff = std::fs::metadata(&marker)
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let snap = scan(&dcim);
    let files = phonekit_domain::newer_than(&snap, cutoff);
    let count = files.len();
    if count > 0 {
        RsyncPhotoSync.sync(&dcim, &files)?;
    }
    std::fs::write(&marker, "")
        .map_err(|e| PhonekitError::Io(format!("write sync marker: {e}")))?;
    Ok(count)
}

/// Hashes files whose sizes collide (blake3), returning hash -> paths.
/// Size prefilter keeps this cheap on large trees.
pub fn hash_dupes(roots: &[PathBuf]) -> std::collections::HashMap<String, Vec<String>> {
    let mut by_size: std::collections::HashMap<u64, Vec<PathBuf>> =
        std::collections::HashMap::new();
    for root in roots {
        for (path, (size, _)) in scan(root) {
            by_size.entry(size).or_default().push(path);
        }
    }
    let mut by_hash: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    for (size, paths) in &by_size {
        if paths.len() < 2 || *size == 0 {
            continue;
        }
        for path in paths {
            if let Ok(mut file) = std::fs::File::open(path) {
                let mut hasher = blake3::Hasher::new();
                if hasher.update_reader(&mut file).is_ok() {
                    let hex = hasher.finalize().to_hex().to_string();
                    by_hash
                        .entry(hex)
                        .or_default()
                        .push(path.display().to_string());
                }
            }
        }
    }
    by_hash
}

pub fn make_qr_png(text: &str) -> Result<PathBuf, PhonekitError> {
    let code = qrcode::QrCode::new(text.as_bytes())
        .map_err(|e| PhonekitError::Probe(format!("qr encode: {e}")))?;
    let width = code.width() as u32;
    let cells: Vec<bool> = code
        .to_colors()
        .iter()
        .map(|c| *c != qrcode::Color::Light)
        .collect();
    let scale: u32 = 8;
    let quiet: u32 = 2;
    let size = (width + quiet * 2) * scale;
    let mut buf = image::ImageBuffer::<image::Luma<u8>, Vec<u8>>::new(size, size);
    for y in 0..width {
        for x in 0..width {
            let dark = cells[(y * width + x) as usize];
            let px = if dark { 0u8 } else { 255u8 };
            let ox = (x + quiet) * scale;
            let oy = (y + quiet) * scale;
            for dy in 0..scale {
                for dx in 0..scale {
                    buf.put_pixel(ox + dx, oy + dy, image::Luma([px]));
                }
            }
        }
    }
    let dir = home().join("storage").join("shared").join("Download");
    std::fs::create_dir_all(&dir).map_err(|e| PhonekitError::Io(format!("mkdir Download: {e}")))?;
    let secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = dir.join(format!("qr-{secs}.png"));
    image::DynamicImage::ImageLuma8(buf)
        .save(&path)
        .map_err(|e| PhonekitError::Io(format!("save qr png: {e}")))?;
    Ok(path)
}

pub fn git_backup() -> Result<usize, PhonekitError> {
    let repos_dir = home().join("git");
    let bundles_dir = home().join("git-backups");
    std::fs::create_dir_all(&bundles_dir)
        .map_err(|e| PhonekitError::Io(format!("mkdir git-backups: {e}")))?;
    let mut bundles: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&repos_dir) {
        for entry in entries.flatten() {
            let repo = entry.path();
            if !repo.is_dir() || !repo.join(".git").exists() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let bundle = bundles_dir.join(format!("{name}.bundle"));
            let status = Command::new("git")
                .args([
                    "-C",
                    &repo.to_string_lossy(),
                    "bundle",
                    "create",
                    &bundle.to_string_lossy(),
                    "--all",
                ])
                .status()
                .map_err(|e| PhonekitError::Probe(format!("spawn git bundle: {e}")))?;
            if !status.success() {
                return Err(PhonekitError::Probe(format!(
                    "git bundle failed for {name}"
                )));
            }
            bundles.push(bundle);
        }
    }
    if !bundles.is_empty() {
        rsync_to_mac(
            &bundles_dir,
            &bundles,
            &format!("{}/git-backups/", mac_backup_dir()),
        )?;
    }
    Ok(bundles.len())
}

pub fn ship_logs() -> Result<usize, PhonekitError> {
    let home_dir = home();
    let names = [
        "battery.log",
        "netinfo.log",
        "photo-index.jsonl",
        "storage-report.log",
        "dedupe-report.txt",
        "phone-backup-rsync.log",
        "bwtest.log",
    ];
    let files: Vec<PathBuf> = names
        .iter()
        .map(|n| home_dir.join(n))
        .filter(|p| p.exists())
        .collect();
    let count = files.len();
    if count > 0 {
        rsync_to_mac(
            &home_dir,
            &files,
            &format!("{}/phone-logs/", mac_backup_dir()),
        )?;
    }
    Ok(count)
}

pub fn bwtest() -> Result<String, PhonekitError> {
    let file = home().join("bwtest.bin");
    if !file.exists() {
        std::fs::write(&file, vec![b'B'; 5 * 1024 * 1024])
            .map_err(|e| PhonekitError::Io(format!("write bwtest.bin: {e}")))?;
    }
    let bytes = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
    let start = std::time::Instant::now();
    rsync_to_mac(&home(), &[file], &format!("{}/bwtest/", mac_backup_dir()))?;
    let elapsed = start.elapsed().as_secs_f64();
    Ok(phonekit_domain::format_bwtest_line(
        &timestamp()?,
        bytes,
        elapsed,
    ))
}

fn dcim_file(rel: &str) -> Option<PathBuf> {
    let root = dcim_dir();
    let canonical = root.join(rel).canonicalize().ok()?;
    let canonical_root = root.canonicalize().ok()?;
    if canonical.starts_with(&canonical_root) {
        Some(canonical)
    } else {
        None
    }
}

pub fn gallery_entries() -> Vec<String> {
    let dcim = dcim_dir();
    let snap = scan(&dcim);
    let mut items: Vec<(SystemTime, String)> = snap
        .iter()
        .filter(|(p, _)| phonekit_domain::is_image_path(p))
        .filter_map(|(p, (_, mtime))| {
            p.strip_prefix(&dcim)
                .ok()
                .map(|rel| (*mtime, rel.display().to_string()))
        })
        .collect();
    items.sort_by_key(|a| std::cmp::Reverse(a.0));
    items.truncate(60);
    items.into_iter().map(|(_, rel)| rel).collect()
}

fn thumb_bytes(rel: &str) -> Option<Vec<u8>> {
    let source = dcim_file(rel)?;
    let cache_dir = home().join("thumb-cache");
    std::fs::create_dir_all(&cache_dir).ok()?;
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(rel.as_bytes());
    let cache_path = cache_dir.join(format!("{:x}.jpg", hasher.finalize()));
    if let Ok(bytes) = std::fs::read(&cache_path) {
        return Some(bytes);
    }
    let img = image::open(&source).ok()?;
    let thumb = img.thumbnail(480, 480);
    let mut out = std::io::Cursor::new(Vec::new());
    thumb.write_to(&mut out, image::ImageFormat::Jpeg).ok()?;
    let bytes = out.into_inner();
    let _ = std::fs::write(&cache_path, &bytes);
    Some(bytes)
}

fn respond_bytes(
    stream: &mut std::net::TcpStream,
    code: u16,
    text: &str,
    content_type: &str,
    body: &[u8],
    cache_control: &str,
) {
    let header = format!(
        "HTTP/1.1 {code} {text}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: {cache_control}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
}

pub fn rotate_if_large(path: &Path, max_bytes: u64) -> Result<bool, PhonekitError> {
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if size <= max_bytes {
        return Ok(false);
    }
    let rotated = PathBuf::from(format!("{}.1", path.display()));
    std::fs::rename(path, &rotated)
        .map_err(|e| PhonekitError::Io(format!("rotate {}: {e}", path.display())))?;
    std::fs::File::create(path)
        .map_err(|e| PhonekitError::Io(format!("recreate {}: {e}", path.display())))?;
    Ok(true)
}

pub fn dir_total_bytes(path: &Path) -> u64 {
    scan(path).values().map(|(size, _)| *size).sum()
}

pub fn move_to_quarantine(files: &[String]) -> Result<usize, PhonekitError> {
    let dest_root = home()
        .join("storage")
        .join("shared")
        .join("Download")
        .join("phonekit-quarantine");
    std::fs::create_dir_all(&dest_root)
        .map_err(|e| PhonekitError::Io(format!("mkdir quarantine: {e}")))?;
    let mut moved = 0;
    for src_str in files {
        let src = PathBuf::from(src_str);
        let Some(name) = src.file_name() else {
            continue;
        };
        let mut dest = dest_root.join(name);
        let mut n = 2;
        while dest.exists() {
            dest = dest_root.join(format!("{}-{n}", name.to_string_lossy()));
            n += 1;
        }
        std::fs::rename(&src, &dest)
            .map_err(|e| PhonekitError::Io(format!("quarantine {}: {e}", src.display())))?;
        moved += 1;
    }
    Ok(moved)
}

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

/// Tile packs (mbtiles) searched in `tiles.mbtiles` at home/shared root
/// and in `mbtiles/` directories under both.
fn mbtiles_candidates() -> Vec<PathBuf> {
    let mut paths = vec![
        home().join("tiles.mbtiles"),
        home().join("storage/shared/tiles.mbtiles"),
    ];
    for dir in [
        home().join("mbtiles"),
        home().join("storage/shared/mbtiles"),
    ] {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("mbtiles"))
                    .unwrap_or(false)
                {
                    paths.push(path);
                }
            }
        }
    }
    paths.sort();
    paths.dedup();
    paths
}

fn tile_pack_names() -> Vec<String> {
    mbtiles_candidates()
        .iter()
        .filter(|p| p.exists())
        .filter_map(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .collect()
}

fn mbtiles_tile(z: u32, x: u32, y: u32) -> Option<Vec<u8>> {
    use rusqlite::{params, Connection, OptionalExtension};
    // mbtiles rows use TMS tile_row (bottom-up); slippy y is top-down.
    let tms_row = ((1u32 << z) - 1).saturating_sub(y);
    for path in mbtiles_candidates() {
        if !path.exists() {
            continue;
        }
        let Ok(conn) = Connection::open(&path) else {
            continue;
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT tile_data FROM tiles WHERE zoom_level = ?1 AND tile_column = ?2 AND tile_row = ?3",
        ) else {
            continue;
        };
        let data: Option<Vec<u8>> = stmt
            .query_row(params![z, x, tms_row], |row| row.get(0))
            .optional()
            .ok()
            .flatten();
        if let Some(bytes) = data {
            return Some(bytes);
        }
    }
    None
}

fn image_content_type(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        "image/jpeg"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "application/octet-stream"
    }
}

/// Tile source order: disk cache, local mbtiles packs, then server-side
/// fetch from the tile provider (phone egress), cached on disk. Browsers
/// never contact the provider directly.
fn tile_data(z: u32, x: u32, y: u32) -> Option<(Vec<u8>, &'static str)> {
    let cache_dir = home().join("tile-cache");
    std::fs::create_dir_all(&cache_dir).ok()?;
    let cache_path = cache_dir.join(format!("{z}_{x}_{y}.png"));
    if let Ok(bytes) = std::fs::read(&cache_path) {
        let ct = image_content_type(&bytes);
        return Some((bytes, ct));
    }
    if let Some(bytes) = mbtiles_tile(z, x, y) {
        let ct = image_content_type(&bytes);
        return Some((bytes, ct));
    }
    if !read_config().tile_fetch_enabled {
        return None;
    }
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = cache_dir.join(format!("{z}_{x}_{y}.{nanos}.tmp"));
    let url = format!("https://tile.openstreetmap.org/{z}/{x}/{y}.png");
    let status = Command::new("curl")
        .args([
            "-s",
            "-m",
            "15",
            "-A",
            "phonekit/0.1 (personal tailnet server)",
            "-o",
            &tmp_path.to_string_lossy(),
            &url,
        ])
        .status()
        .ok()?;
    if !status.success() {
        let _ = std::fs::remove_file(&tmp_path);
        return None;
    }
    std::fs::rename(&tmp_path, &cache_path).ok()?;
    let bytes = std::fs::read(&cache_path).ok()?;
    let ct = image_content_type(&bytes);
    Some((bytes, ct))
}

fn fix_from_owntracks_value(v: &serde_json::Value) -> Option<phonekit_domain::LocationFix> {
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

fn append_audit(action: &str, detail: &str) {
    let detail: String = detail.chars().take(80).collect();
    let line = format!("{} {action} {detail}", timestamp().unwrap_or_default());
    let _ = append_line(&home().join("audit.log"), &line);
}

fn read_tail_text(path: &Path, max_bytes: u64) -> String {
    use std::io::{Read as _, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(max_bytes);
    if f.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let mut bytes = Vec::new();
    if f.read_to_end(&mut bytes).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&bytes).to_string();
    if start > 0 {
        match text.find('\n') {
            Some(i) => text[i + 1..].to_string(),
            None => text,
        }
    } else {
        text
    }
}

fn load_history() -> Vec<phonekit_domain::LocationFix> {
    read_tail_text(&home().join("owntracks-history.jsonl"), 1_048_576)
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter_map(|v| fix_from_owntracks_value(&v))
        .collect()
}

fn audit_tail() -> Vec<String> {
    let text = read_tail_text(&home().join("audit.log"), 65_536);
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let start = lines.len().saturating_sub(5);
    lines[start..].to_vec()
}

pub fn serve() -> Result<(), PhonekitError> {
    let addr = serve_addr();
    let listener = std::net::TcpListener::bind(&addr)
        .map_err(|e| PhonekitError::Io(format!("bind {addr}: {e}")))?;
    println!("serving http://{addr}/");
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            continue;
        };
        // Thread per connection: thumbnail decodes must run in parallel,
        // not serialize behind each other (gallery was ~1 photo/5-10s).
        std::thread::spawn(move || handle_stream(stream));
    }
    Ok(())
}

/// Reads one HTTP request, looping until the Content-Length body
/// is complete. A single `read()` returns whatever segment arrived
/// first — headers and body in separate segments read as an empty
/// body, which the /owntracks handler would then write over the
/// stored fix (truncating it; observed on the Mac mirror 2026-12-13).
fn read_http_request(stream: &mut std::net::TcpStream) -> String {
    use std::io::Read as _;
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&buf[..pos]);
                    let content_length = headers
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                v.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    if buf.len() >= pos + 4 + content_length {
                        break;
                    }
                }
                if buf.len() > 65_536 {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&buf).to_string()
}

fn handle_stream(mut stream: std::net::TcpStream) {
    {
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
        let request = read_http_request(&mut stream);
        let method = request
            .split_whitespace()
            .next()
            .unwrap_or("GET")
            .to_string();
        let path = request
            .split_whitespace()
            .nth(1)
            .unwrap_or("/")
            .split('?')
            .next()
            .unwrap_or("/")
            .to_string();
        let body = request.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
        if path == "/healthz" {
            respond(&mut stream, 200, "OK", "text/plain", "ok");
        } else if path == "/owntracks" {
            if method == "POST" {
                // Stale-replay guard: OwnTracks re-publishes its retained
                // cached fix verbatim (same tst) when Android serves it
                // from cache — on 2026-12-12 it did so every 2 minutes for
                // 16h while the phone drove elsewhere, freezing the status
                // page coords. Never let such a POST rewind
                // owntracks-last.json or re-enter history; accept with 200
                // so the app does not queue and retry-storm. Unparseable
                // or empty bodies (fragmented POSTs) never touch the
                // stored fix — writing them would truncate it.
                let incoming = serde_json::from_str::<serde_json::Value>(&body)
                    .ok()
                    .and_then(|v| fix_from_owntracks_value(&v));
                let stored_tst = std::fs::read_to_string(home().join("owntracks-last.json"))
                    .ok()
                    .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                    .and_then(|v| fix_from_owntracks_value(&v))
                    .and_then(|f| f.tst_epoch);
                let stale = phonekit_domain::is_stale_fix(
                    stored_tst,
                    incoming.as_ref().and_then(|f| f.tst_epoch),
                );
                if incoming.is_none() || stale {
                    respond(&mut stream, 200, "OK", "text/plain", "ok");
                } else if let Err(e) = std::fs::write(home().join("owntracks-last.json"), &body) {
                    respond(
                        &mut stream,
                        500,
                        "Internal Server Error",
                        "text/plain",
                        &format!("write owntracks: {e}"),
                    );
                } else {
                    {
                        if let Some(fix) = incoming {
                            let prev = load_history().last().cloned();
                            // Persistent store: every accepted fix goes to
                            // the SQLite outbox (pushed to the Mac when
                            // reachable); the JSONL keeps only the
                            // jitter-deduped tail for the page.
                            location_store::record_location(
                                &fix,
                                phonekit_domain::location_record::LocationSource::OwnTracks,
                            );
                            let is_dupe = prev
                                .as_ref()
                                .map(|p| phonekit_domain::is_duplicate_fix(p, &fix))
                                .unwrap_or(false);
                            if !is_dupe {
                                let _ = append_line(
                                    &home().join("owntracks-history.jsonl"),
                                    &phonekit_domain::render_location_json(&fix),
                                );
                            }
                            let cfg = read_config();
                            if let (Some(p), Some((clat, clon, radius))) =
                                (prev.as_ref(), phonekit_domain::valid_geofence(&cfg))
                            {
                                if let Some(kind) = phonekit_domain::geofence_transition(
                                    p, &fix, clat, clon, radius,
                                ) {
                                    let detail = format!("{},{}", fix.lat, fix.lon);
                                    let _ = write_alert(kind, &detail);
                                    append_audit(kind, &detail);
                                }
                            }
                        }
                    }
                    respond(&mut stream, 200, "OK", "text/plain", "ok");
                }
            } else {
                respond(
                    &mut stream,
                    405,
                    "Method Not Allowed",
                    "text/plain",
                    "POST only",
                );
            }
        } else if path == "/hook/checkin" {
            if method == "POST" {
                let ts = timestamp().unwrap_or_default();
                let content = phonekit_domain::render_checkin_md(
                    &ts,
                    body.trim(),
                    latest_location().as_ref(),
                );
                let dir = notes_dir().join("checkins");
                let result = std::fs::create_dir_all(&dir).and_then(|()| {
                    std::fs::write(dir.join(phonekit_domain::checkin_filename(&ts)), content)
                });
                match result {
                    Ok(()) => {
                        append_audit("checkin", body.trim());
                        respond(&mut stream, 200, "OK", "text/plain", "check-in saved")
                    }
                    Err(e) => respond(
                        &mut stream,
                        500,
                        "Internal Server Error",
                        "text/plain",
                        &e.to_string(),
                    ),
                }
            } else {
                respond(
                    &mut stream,
                    405,
                    "Method Not Allowed",
                    "text/plain",
                    "POST only",
                );
            }
        } else if path == "/hook/clip" {
            if method == "POST" {
                match clipboard_set(body.trim()) {
                    Ok(()) => {
                        append_audit("hook-clip", body.trim());
                        respond(&mut stream, 200, "OK", "text/plain", "clipboard set")
                    }
                    Err(e) => respond(
                        &mut stream,
                        500,
                        "Internal Server Error",
                        "text/plain",
                        &e.to_string(),
                    ),
                }
            } else {
                respond(
                    &mut stream,
                    405,
                    "Method Not Allowed",
                    "text/plain",
                    "POST only",
                );
            }
        } else if path == "/hook/battery" {
            match TermuxBatteryProbe.read() {
                Ok(reading) => respond(
                    &mut stream,
                    200,
                    "OK",
                    "application/json",
                    &phonekit_domain::render_battery_json(&reading),
                ),
                Err(e) => respond(
                    &mut stream,
                    500,
                    "Internal Server Error",
                    "text/plain",
                    &e.to_string(),
                ),
            }
        } else if path == "/hook/sync" {
            if method == "POST" {
                // Detached: an incremental push can still take a while over
                // cellular and must not block the single-threaded loop.
                append_audit("hook-sync", "started");
                std::thread::spawn(|| {
                    let _ = sync_all_now();
                });
                respond(&mut stream, 202, "Accepted", "text/plain", "sync started");
            } else {
                respond(
                    &mut stream,
                    405,
                    "Method Not Allowed",
                    "text/plain",
                    "POST only",
                );
            }
        } else if path == "/gallery" {
            let entries = gallery_entries();
            let html = phonekit_domain::render_gallery_html(&entries);
            // Warm the thumb cache in the background while the browser
            // requests individual thumbs (each is also generated on miss).
            std::thread::spawn(move || {
                for rel in &entries {
                    let _ = thumb_bytes(rel);
                }
            });
            respond(&mut stream, 200, "OK", "text/html; charset=utf-8", &html);
        } else if path.starts_with("/tile/") {
            let parts: Vec<&str> = path.split('/').collect();
            let parsed = if parts.len() == 5 {
                let y = parts[4].strip_suffix(".png").unwrap_or(parts[4]);
                match (
                    parts[2].parse::<u32>(),
                    parts[3].parse::<u32>(),
                    y.parse::<u32>(),
                ) {
                    (Ok(z), Ok(x), Ok(yy)) if phonekit_domain::valid_tile(z, x, yy) => {
                        Some((z, x, yy))
                    }
                    _ => None,
                }
            } else {
                None
            };
            match parsed.and_then(|(z, x, y)| tile_data(z, x, y)) {
                Some((bytes, ct)) => {
                    respond_bytes(&mut stream, 200, "OK", ct, &bytes, "public, max-age=86400")
                }
                None => respond(
                    &mut stream,
                    404,
                    "Not Found",
                    "text/plain",
                    "tile not found",
                ),
            }
        } else if let Some(rel) = path.strip_prefix("/thumb/") {
            let rel_owned = rel.replace("%20", " ");
            match thumb_bytes(&rel_owned) {
                Some(bytes) => respond_bytes(
                    &mut stream,
                    200,
                    "OK",
                    "image/jpeg",
                    &bytes,
                    "public, max-age=86400",
                ),
                None => respond(&mut stream, 404, "Not Found", "text/plain", "not found"),
            }
        } else if let Some(rel) = path.strip_prefix("/img/") {
            let rel_owned = rel.replace("%20", " ");
            match dcim_file(&rel_owned).and_then(|p| std::fs::read(&p).ok()) {
                Some(bytes) => {
                    let ct = if rel_owned.to_ascii_lowercase().ends_with(".png") {
                        "image/png"
                    } else {
                        "image/jpeg"
                    };
                    respond_bytes(&mut stream, 200, "OK", ct, &bytes, "public, max-age=86400");
                }
                None => respond(&mut stream, 404, "Not Found", "text/plain", "not found"),
            }
        } else if path == "/location.json" {
            match latest_location() {
                Some(fix) => respond(
                    &mut stream,
                    200,
                    "OK",
                    "application/json",
                    &phonekit_domain::render_location_json(&fix),
                ),
                None => respond(
                    &mut stream,
                    404,
                    "Not Found",
                    "application/json",
                    "{\"error\":\"no gps logger data\"}",
                ),
            }
        } else if path == "/settings" && method == "POST" {
            let fields = phonekit_domain::parse_form(&body);
            let get = |key: &str| {
                fields
                    .iter()
                    .find(|(k, _)| k == key)
                    .map(|(_, v)| v.clone())
            };
            let mut cfg = read_config();
            match get("device_name") {
                Some(v) if !v.trim().is_empty() => cfg.device_name = Some(v.trim().to_string()),
                Some(_) => cfg.device_name = None,
                None => {}
            }
            if let Some(q) = get("watch_quiet_secs").and_then(|v| v.trim().parse::<u64>().ok()) {
                cfg.watch_quiet_secs = Some(phonekit_domain::valid_quiet_secs(q));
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
            match write_config(&cfg) {
                Ok(()) => {
                    append_audit("settings", "saved");
                    let html = phonekit_domain::render_settings_html(&cfg, true);
                    respond(&mut stream, 200, "OK", "text/html; charset=utf-8", &html);
                }
                Err(e) => respond(
                    &mut stream,
                    500,
                    "Internal Server Error",
                    "text/plain",
                    &e.to_string(),
                ),
            }
        } else if path == "/settings" {
            let mut cfg = read_config();
            if cfg.device_name.is_none() {
                cfg.device_name = Some(device_name());
            }
            let html = phonekit_domain::render_settings_html(&cfg, false);
            respond(&mut stream, 200, "OK", "text/html; charset=utf-8", &html);
        } else if path == "/map" {
            let html = phonekit_domain::render_interactive_map_html(latest_location().as_ref());
            respond(&mut stream, 200, "OK", "text/html; charset=utf-8", &html);
        } else if path == "/status.json" {
            let json = phonekit_domain::render_status_json(&gather_status());
            respond(&mut stream, 200, "OK", "application/json", &json);
        } else if path == "/" || path == "/notes" || path == "/notes/" {
            let html = phonekit_domain::render_status_html(&gather_status());
            respond(&mut stream, 200, "OK", "text/html; charset=utf-8", &html);
        } else if let Some(rel) = path.strip_prefix("/notes/") {
            let rel_owned = rel.replace("%20", " ");
            match render_note(&rel_owned) {
                Some(html) => respond(&mut stream, 200, "OK", "text/html; charset=utf-8", &html),
                None => respond(&mut stream, 404, "Not Found", "text/plain", "not found"),
            }
        } else {
            respond(&mut stream, 404, "Not Found", "text/plain", "not found");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_config_parsing() {
        let cfg = parse_toml_config(
            "device_name = \"Bob's Phone\"\nwatch_quiet_secs = 30\ntile_fetch_enabled = false\nmac_host = \"u@h\"\n\n[geofence]\nlat = 34.5\nlon = -79.3\nradius_m = 800\n",
        )
        .unwrap();
        assert_eq!(cfg.device_name.as_deref(), Some("Bob's Phone"));
        assert_eq!(cfg.watch_quiet_secs, Some(30));
        assert!(!cfg.tile_fetch_enabled);
        assert_eq!(cfg.mac_host.as_deref(), Some("u@h"));
        assert_eq!(cfg.geofence_lat, Some(34.5));
        assert_eq!(cfg.geofence_radius_m, Some(800));
        assert!(parse_toml_config("not = [valid").is_none());
    }
}
