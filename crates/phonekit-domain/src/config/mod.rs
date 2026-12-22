//! Phonekit configuration model and legacy key=value parsing.

/// Parses `device_name=...` from phonekit config text (key=value lines,
/// `#` comments ignored). Returns None when unset or empty.
#[derive(Debug, Clone, PartialEq)]
pub struct PhonekitConfig {
    pub device_name: Option<String>,
    pub watch_quiet_secs: Option<u64>,
    pub page_refresh_secs: Option<u64>,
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
            page_refresh_secs: None,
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
                "page_refresh_secs" => {
                    if let Ok(n) = value.parse::<u64>() {
                        cfg.page_refresh_secs = Some(n);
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

/// Status-page auto-refresh interval; same bounds as the watch quiet
/// period. Absent means no auto-refresh.
pub fn valid_refresh_secs(v: u64) -> u64 {
    v.clamp(5, 3600)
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
