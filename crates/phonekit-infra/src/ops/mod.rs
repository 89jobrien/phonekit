//! Miscellaneous system operations: git backup, log shipping, bandwidth
//! test, QR codes, storage rows, network addresses.

use crate::*;
use phonekit_domain::PhonekitError;
use std::path::PathBuf;
use std::process::Command;
use std::time::SystemTime;

const DEFAULT_MAC_BACKUP_DIR: &str = "/path/to/mac-backup";

pub(crate) fn mac_backup_dir() -> String {
    read_config()
        .mac_backup_dir
        .unwrap_or_else(|| DEFAULT_MAC_BACKUP_DIR.to_string())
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
