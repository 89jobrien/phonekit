//! Config persistence adapter: ~/.phonekit.toml (canonical) with
//! legacy ~/.phonekit.conf key=value fallback.
//!
//! Implements the domain `ConfigStore` port with explicit paths
//! (constructor injection):
//! - `load`: missing TOML file -> legacy file if readable, else
//!   defaults. A TOML file that exists but does not parse is an
//!   `Err` the caller can see (never a silent legacy/default fallback).
//! - `save`: canonical TOML, written atomically (temp file + rename,
//!   matching the tile-cache pattern).

use crate::*;
use phonekit_domain::{ConfigStore, PhonekitConfig, PhonekitError};
use std::path::PathBuf;
use std::process::Command;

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
    page_refresh_secs: Option<u64>,
    tile_fetch_enabled: Option<bool>,
    mac_host: Option<String>,
    mac_key: Option<String>,
    mac_backup_dir: Option<String>,
    serve_addr: Option<String>,
    geofence: Option<TomlGeofence>,
}

/// Parses canonical TOML config text. Returns `None` on invalid TOML -
/// callers decide whether that is an error (`FileConfigStore::load`
/// makes it one) or a fallback.
pub fn parse_toml_config(text: &str) -> Option<PhonekitConfig> {
    let parsed: TomlConfig = toml::from_str(text).ok()?;
    let geo = parsed.geofence.unwrap_or_default();
    Some(PhonekitConfig {
        device_name: parsed.device_name,
        watch_quiet_secs: parsed.watch_quiet_secs,
        page_refresh_secs: parsed.page_refresh_secs,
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

fn toml_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn render_toml_config(cfg: &PhonekitConfig) -> String {
    let mut out = String::from(
        "# phonekit config — edits take effect on next page load, no restart needed.\n",
    );
    if let Some(name) = &cfg.device_name {
        out.push_str(&format!("device_name = \"{}\"\n", toml_escape(name)));
    }
    if let Some(q) = cfg.watch_quiet_secs {
        out.push_str(&format!("watch_quiet_secs = {q}\n"));
    }
    if let Some(r) = cfg.page_refresh_secs {
        out.push_str(&format!("page_refresh_secs = {r}\n"));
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
    out
}

pub struct FileConfigStore {
    toml_path: PathBuf,
    legacy_path: PathBuf,
}

impl FileConfigStore {
    pub fn new(toml_path: PathBuf, legacy_path: PathBuf) -> Self {
        FileConfigStore {
            toml_path,
            legacy_path,
        }
    }

    /// Load with the retained-wrapper semantics: a broken TOML file is
    /// logged and treated as defaults instead of being silently hidden.
    pub fn load_or_default(&self) -> PhonekitConfig {
        match self.load() {
            Ok(cfg) => cfg,
            Err(e) => {
                eprintln!("config: {e}; using defaults");
                PhonekitConfig::default()
            }
        }
    }

    fn load_legacy(&self) -> PhonekitConfig {
        match std::fs::read_to_string(&self.legacy_path) {
            Ok(text) => phonekit_domain::parse_config(&text),
            Err(_) => PhonekitConfig::default(),
        }
    }
}

impl ConfigStore for FileConfigStore {
    fn load(&self) -> Result<PhonekitConfig, PhonekitError> {
        match std::fs::read_to_string(&self.toml_path) {
            Ok(text) => parse_toml_config(&text).ok_or_else(|| {
                PhonekitError::Io(format!("parse {}: invalid TOML", self.toml_path.display()))
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(self.load_legacy()),
            Err(e) => Err(PhonekitError::Io(format!(
                "read {}: {e}",
                self.toml_path.display()
            ))),
        }
    }

    fn save(&self, cfg: &PhonekitConfig) -> Result<(), PhonekitError> {
        let tmp = self.toml_path.with_extension("toml.tmp");
        std::fs::write(&tmp, render_toml_config(cfg))
            .map_err(|e| PhonekitError::Io(format!("write {}: {e}", tmp.display())))?;
        std::fs::rename(&tmp, &self.toml_path)
            .map_err(|e| PhonekitError::Io(format!("rename {}: {e}", self.toml_path.display())))
    }
}

pub(crate) fn default_config_store() -> FileConfigStore {
    FileConfigStore::new(home().join(".phonekit.toml"), home().join(".phonekit.conf"))
}

/// Loads config through the `ConfigStore` adapter. A broken TOML file
/// is logged and treated as defaults instead of silently falling back
/// to the legacy file.
pub fn read_config() -> phonekit_domain::PhonekitConfig {
    default_config_store().load_or_default()
}

pub fn write_config(cfg: &phonekit_domain::PhonekitConfig) -> Result<(), PhonekitError> {
    use phonekit_domain::ConfigStore as _;
    default_config_store().save(cfg)
}

pub(crate) fn device_name() -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(name: &str) -> FileConfigStore {
        let dir =
            std::env::temp_dir().join(format!("phonekit-config-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        FileConfigStore::new(dir.join(".phonekit.toml"), dir.join(".phonekit.conf"))
    }

    fn full_config() -> PhonekitConfig {
        PhonekitConfig {
            device_name: Some("Bob's \"Phone\"".to_string()),
            watch_quiet_secs: Some(30),
            page_refresh_secs: Some(30),
            tile_fetch_enabled: false,
            mac_host: Some("u@h".to_string()),
            mac_key: Some("~/.ssh/k".to_string()),
            mac_backup_dir: Some("/backup".to_string()),
            serve_addr: Some("0.0.0.0:8080".to_string()),
            geofence_lat: Some(34.5),
            geofence_lon: Some(-79.3),
            geofence_radius_m: Some(800),
        }
    }

    #[test]
    fn config_round_trips_through_save_and_load() {
        let store = temp_store("round-trip");
        let cfg = full_config();
        store.save(&cfg).expect("save");
        assert_eq!(store.load().expect("load"), cfg);
    }

    #[test]
    fn broken_toml_is_an_error_not_a_silent_fallback() {
        let store = temp_store("broken");
        std::fs::write(&store.toml_path, "not = [valid").expect("write broken toml");
        assert!(store.load().is_err());
    }

    #[test]
    fn missing_files_load_defaults() {
        let store = temp_store("missing");
        assert_eq!(store.load().expect("load"), PhonekitConfig::default());
    }

    #[test]
    fn legacy_file_used_when_toml_missing() {
        let store = temp_store("legacy");
        std::fs::write(&store.legacy_path, "device_name=Old\nwatch_quiet_secs=10\n")
            .expect("write legacy config");
        let cfg = store.load().expect("load");
        assert_eq!(cfg.device_name.as_deref(), Some("Old"));
        assert_eq!(cfg.watch_quiet_secs, Some(10));
    }

    #[test]
    fn toml_config_parsing() {
        let cfg = parse_toml_config(
            "device_name = \"Bob's Phone\"\nwatch_quiet_secs = 30\ntile_fetch_enabled = false\nmac_host = \"u@h\"\n\n[geofence]\nlat = 34.5\nlon = -79.3\nradius_m = 800\n",
        )
        .expect("valid toml");
        assert_eq!(cfg.device_name.as_deref(), Some("Bob's Phone"));
        assert_eq!(cfg.watch_quiet_secs, Some(30));
        assert!(!cfg.tile_fetch_enabled);
        assert_eq!(cfg.mac_host.as_deref(), Some("u@h"));
        assert_eq!(cfg.geofence_lat, Some(34.5));
        assert_eq!(cfg.geofence_radius_m, Some(800));
        assert!(parse_toml_config("not = [valid").is_none());
    }
}
