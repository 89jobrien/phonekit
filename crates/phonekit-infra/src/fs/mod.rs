//! Local filesystem adapter: scan, line append, hashing, quarantine,
//! rotation, audit log.

use crate::*;
use phonekit_domain::{PhonekitError, Snapshot};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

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

/// Port adapter for `phonekit_domain::DirectoryScanner`.
pub struct FilesystemScanner;

impl phonekit_domain::DirectoryScanner for FilesystemScanner {
    fn scan(&self, root: &Path) -> Snapshot {
        scan(root)
    }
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

pub(crate) fn list_relative_files(root: &Path) -> Vec<String> {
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

pub(crate) fn append_audit(action: &str, detail: &str) {
    let detail: String = detail.chars().take(80).collect();
    let line = format!("{} {action} {detail}", timestamp().unwrap_or_default());
    let _ = append_line(&home().join("audit.log"), &line);
}

pub(crate) fn read_tail_text(path: &Path, max_bytes: u64) -> String {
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

pub(crate) fn audit_tail() -> Vec<String> {
    let text = read_tail_text(&home().join("audit.log"), 65_536);
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let start = lines.len().saturating_sub(5);
    lines[start..].to_vec()
}
