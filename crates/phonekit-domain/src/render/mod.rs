//! Presentation: HTML/JSON/text rendering and form encoding.

use crate::*;
use std::path::Path;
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
/// Saturating uptime arithmetic: absurd-but-parseable inputs (a
/// 20-digit day count) must clamp, never overflow-panic.
pub(crate) fn uptime_secs(days: u64, hours: u64, minutes: u64) -> u64 {
    days.saturating_mul(86_400)
        .saturating_add(hours.saturating_mul(3_600))
        .saturating_add(minutes.saturating_mul(60))
}

pub fn parse_uptime_output(text: &str) -> u64 {
    let Some(after) = text.split(" up ").nth(1) else {
        return 0;
    };
    let mut parts = after.split(',');
    let first = parts.next().unwrap_or("").trim();
    let parse_hm = |s: &str| -> (u64, u64) {
        let mut it = s.split(':');
        let h: u64 = it.next().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        let m: u64 = it.next().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        (h, m)
    };
    if first.contains("day") {
        let days: u64 = first
            .split_whitespace()
            .next()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let (hours, minutes) = parse_hm(parts.next().unwrap_or("").trim());
        uptime_secs(days, hours, minutes)
    } else if first.contains(':') {
        let (hours, minutes) = parse_hm(first);
        uptime_secs(0, hours, minutes)
    } else if first.contains("min") {
        let minutes: u64 = first
            .split_whitespace()
            .next()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        uptime_secs(0, 0, minutes)
    } else {
        0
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
    let refresh_val = cfg
        .page_refresh_secs
        .map(|r| r.to_string())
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
         <label>Status page auto-refresh (seconds, 5-3600, blank = off)<input name=\"page_refresh_secs\" type=\"number\" min=\"5\" max=\"3600\" value=\"{refresh_val}\"></label>\
         <label>Tile fetching (server-side fetch on cache/mbtiles miss)<select name=\"tile_fetch_enabled\"><option value=\"enabled\"{enabled_sel}>Enabled</option><option value=\"disabled\"{disabled_sel}>Disabled (cache/mbtiles only)</option></select></label>\
         <label>Geofence latitude (blank = off)<input name=\"geofence_lat\" type=\"number\" step=\"any\" value=\"{geo_lat_val}\"></label>\
         <label>Geofence longitude<input name=\"geofence_lon\" type=\"number\" step=\"any\" value=\"{geo_lon_val}\"></label>\
         <label>Geofence radius (meters, blank = 500)<input name=\"geofence_radius_m\" type=\"number\" min=\"50\" max=\"100000\" value=\"{geo_radius_val}\"></label>\
         <button type=\"submit\">Save</button></form>\
         <p>Device name and tile fetching apply immediately. Quiet period applies on next watch restart.</p>\
         </body></html>"
    )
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
    let refresh = match report.page_refresh_secs {
        Some(secs) if secs > 0 => format!("<meta http-equiv=\"refresh\" content=\"{secs}\">"),
        _ => String::new(),
    };
    format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <link rel=\"icon\" href=\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 100 100'><text y='.9em' font-size='90'>📱</text></svg>\">{refresh}\
         <title>{device} status</title>\
         <style>body{{font-family:system-ui,sans-serif;background:#111;color:#eee;max-width:720px;margin:2rem auto;padding:0 1rem}}a{{color:#8ab4ff}}pre{{background:#1c1c1c;padding:1rem;overflow-x:auto}}.map{{position:relative;width:384px;height:384px;overflow:hidden;border-radius:8px;margin:.5rem 0}}.map img{{position:absolute;width:256px;height:256px}}.marker{{position:absolute;width:14px;height:14px;background:#e33;border:2px solid #fff;border-radius:50%;left:185px;top:185px;box-shadow:0 0 4px #0008}}</style>\
         </head><body><h1>{device} status</h1>\
         <p>Battery: {battery}</p><p>Disk: {disk}</p><p>Uptime: {}</p><p>Updated {updated}</p><p>{location_line}</p>{driving_line}{miles_line}{map_html}\
         <p><a href=\"/gallery\">Photo gallery</a> · <a href=\"/settings\">Settings</a></p><p>Syncthing {syncthing_line}</p><p>{thumb_line}</p><p>{packs_line}</p><h2>Services</h2><ul>{service_items}</ul><h2>Notes</h2><ul>{notes_items}</ul>\
         <h2>Recent actions</h2><pre>{audit_tail}</pre>{sparkline}<h2>Recent battery log</h2><pre>{tail}</pre></body></html>",
        format_uptime(report.uptime_secs)
    )
}
