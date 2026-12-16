//! Termux:API adapters: battery probe, clipboard, location poll.

use crate::*;
use phonekit_domain::{BatteryHealth, BatteryProbe, BatteryReading, ChargeStatus, PhonekitError};
use std::path::PathBuf;
use std::process::Command;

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
    // Termux:API output carries no timestamp; stamp one so the page
    // (and doctor's freshness check) can age the fix at all.
    let now_epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let raw = stamp_termux_raw(&raw, now_epoch);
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

/// Adds a `time` epoch field when the Termux:API payload lacks one.
/// Non-JSON input is returned untouched (the parser rejects it later).
fn stamp_termux_raw(raw: &str, now_epoch: u64) -> String {
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(raw) else {
        return raw.to_string();
    };
    if v.get("time").is_none() {
        v["time"] = serde_json::json!(now_epoch);
    }
    v.to_string()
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

#[cfg(test)]
mod tests {
    use super::stamp_termux_raw;

    #[test]
    fn stamp_adds_time_only_when_missing() {
        let stamped = stamp_termux_raw("{\"latitude\":1.5,\"longitude\":2.5}", 1_700_000_000);
        assert!(stamped.contains("\"time\":1700000000"), "{stamped}");
        let kept = stamp_termux_raw("{\"latitude\":1.5,\"time\":123}", 1_700_000_000);
        assert!(kept.contains("\"time\":123"), "{kept}");
        assert_eq!(stamp_termux_raw("not json", 5), "not json");
    }
}
