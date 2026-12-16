//! Location fixes, parsers, trip miles and geofence math.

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
    // f64 parsing accepts "inf"/"NaN"/overflowing exponents ("-79.e3100"),
    // so range-check like parse_termux_location does. Found by fuzzing
    // (crash-450cee27): a non-finite fix poisons distance/geo math.
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return None;
    }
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

/// Stationary near-duplicates (within 100 ft) are not recorded: they add
/// GPS-jitter miles to the odometer and bloat the history file.
pub fn is_duplicate_fix(prev: &LocationFix, cur: &LocationFix) -> bool {
    haversine_mi(prev.lat, prev.lon, cur.lat, cur.lon) * 1609.344 < 30.48
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fuzz crash 450cee27: `"-79.e3100"` parses as an overflowing f64
    /// (infinity). The parser must reject non-finite/out-of-range coords.
    #[test]
    fn parse_last_gpx_point_rejects_non_finite_coords() {
        let crash = r#"<gpx><trk><trksegpt l><trkpt lat="T12:00:00Z</time></trk<g<gpx><trkM><px><trk><trkseg><trkpt lat="gpx3026-12-12T00:></rk><trkseg><trkpt lat="34.4900" lon="-79.e3100"x>
"#;
        assert_eq!(parse_last_gpx_point(crash), None);
    }
}
