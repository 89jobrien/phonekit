//! Raw status probe collection; derivations live in the domain.

use crate::*;
use phonekit_domain::BatteryProbe;
use std::path::PathBuf;
use std::process::Command;
use std::time::SystemTime;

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

pub(crate) fn service_dir() -> PathBuf {
    home()
        .parent()
        .map(|p| p.join("usr/var/service"))
        .unwrap_or_else(|| PathBuf::from("/data/data/com.termux/files/usr/var/service"))
}

fn service_states() -> Vec<phonekit_domain::ServiceState> {
    let svdir = service_dir();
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

fn battery_levels() -> Vec<u8> {
    phonekit_domain::parse_battery_levels(&read_tail_text(&home().join("battery.log"), 262_144))
}

/// Port adapter for `phonekit_domain::StatusSource`: raw probes only,
/// no derivations.
pub struct TermuxStatusSource {
    home: PathBuf,
}

impl TermuxStatusSource {
    pub fn new(home: PathBuf) -> Self {
        TermuxStatusSource { home }
    }
}

impl phonekit_domain::StatusSource for TermuxStatusSource {
    fn snapshot(&self) -> phonekit_domain::services::StatusSnapshot {
        let now_epoch = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        phonekit_domain::services::StatusSnapshot {
            battery: TermuxBatteryProbe.read().ok(),
            disk_use_pct: disk_use_pct(),
            uptime_secs: uptime_secs(),
            generated_at: timestamp().unwrap_or_default(),
            services: service_states(),
            syncthing: syncthing_state(),
            thumb_cache_files: thumb_cache_files(),
            tile_packs: tile_pack_names(),
            device_name: device_name(),
            location: latest_location(),
            history: load_history_from(&self.home),
            now_epoch,
            notes: phonekit_domain::md_notes(&list_relative_files(&notes_dir())),
            audit_tail: audit_tail(),
            battery_levels: battery_levels(),
            battery_tail: battery_tail(),
            page_refresh_secs: read_config().page_refresh_secs,
        }
    }
}

pub fn gather_status() -> phonekit_domain::StatusReport {
    use phonekit_domain::StatusSource as _;
    phonekit_domain::services::assemble_status(TermuxStatusSource::new(home()).snapshot())
}
