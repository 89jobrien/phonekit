//! Battery readings, alerts, lines and duty cycling.

use crate::*;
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
