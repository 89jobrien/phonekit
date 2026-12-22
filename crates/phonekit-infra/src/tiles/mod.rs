//! Map tile adapter: mbtiles packs, disk cache, provider fetch.

use crate::*;
use std::path::PathBuf;
use std::process::Command;
use std::time::SystemTime;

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

pub(crate) fn tile_pack_names() -> Vec<String> {
    mbtiles_candidates()
        .iter()
        .filter(|p| p.exists())
        .filter_map(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .collect()
}

fn mbtiles_tile(z: u32, x: u32, y: u32) -> Option<Vec<u8>> {
    use rusqlite::{Connection, OptionalExtension, params};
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
/// never contact the provider directly. `fetch_enabled` is the adapter
/// configuration passed in by the HTTP handler.
pub(crate) fn tile_data(
    z: u32,
    x: u32,
    y: u32,
    fetch_enabled: bool,
) -> Option<(Vec<u8>, &'static str)> {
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
    if !fetch_enabled {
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
