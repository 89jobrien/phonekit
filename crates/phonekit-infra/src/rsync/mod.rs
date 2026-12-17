//! Photo/DCIM sync to the Mac over tailnet SSH.

use crate::*;
use phonekit_domain::{PhonekitError, PhotoSync};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

const DEFAULT_MAC_HOST: &str = "user@mac.example";

fn mac_host() -> String {
    read_config()
        .mac_host
        .unwrap_or_else(|| DEFAULT_MAC_HOST.to_string())
}

fn mac_key() -> String {
    read_config()
        .mac_key
        .unwrap_or_else(|| home().join(".ssh/id_ed25519").display().to_string())
}

fn photo_dest() -> String {
    format!("{}/phone-backup-files/", mac_backup_dir())
}

/// Photo sync target with constructor-injected configuration.
pub struct RsyncPhotoSync {
    mac_host: String,
    mac_key: String,
    dest: String,
}

impl RsyncPhotoSync {
    pub fn new(mac_host: String, mac_key: String, dest: String) -> Self {
        RsyncPhotoSync {
            mac_host,
            mac_key,
            dest,
        }
    }

    /// Builds the target from the current config once; the composition
    /// root calls this instead of letting `sync()` re-read files.
    pub fn from_config() -> Self {
        RsyncPhotoSync::new(mac_host(), mac_key(), photo_dest())
    }
}

/// rsync `files` (relative to `root`) to `dest` on the Mac over tailnet SSH.
pub fn rsync_to_mac(root: &Path, files: &[PathBuf], dest: &str) -> Result<(), PhonekitError> {
    rsync_to(root, files, &mac_host(), &mac_key(), dest)
}

fn rsync_to(
    root: &Path,
    files: &[PathBuf],
    host: &str,
    key: &str,
    dest: &str,
) -> Result<(), PhonekitError> {
    // Contract: an empty batch is Ok and spawns nothing.
    if files.is_empty() {
        return Ok(());
    }
    let mut list = String::new();
    for f in files {
        let rel = f.strip_prefix(root).unwrap_or(f);
        list.push_str(&format!("{}\n", rel.display()));
    }
    let source = format!("{}/", root.display());
    let mut child = Command::new("rsync")
        .args([
            "-a",
            "--files-from=-",
            "-e",
            &format!("ssh -i {key} -o IdentitiesOnly=yes"),
            &source,
            &format!("{host}:{dest}"),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| PhonekitError::Sync(format!("spawn rsync: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(list.as_bytes());
    }
    let status = child
        .wait()
        .map_err(|e| PhonekitError::Sync(format!("wait rsync: {e}")))?;
    if !status.success() {
        return Err(PhonekitError::Sync(format!(
            "rsync exited with {status} for {} file(s)",
            files.len()
        )));
    }
    Ok(())
}

impl PhotoSync for RsyncPhotoSync {
    fn sync(&self, root: &Path, files: &[PathBuf]) -> Result<(), PhonekitError> {
        rsync_to(root, files, &self.mac_host, &self.mac_key, &self.dest)
    }
}

/// Incremental DCIM push (hook /sync): only files newer than the marker
/// written by the previous hook sync. First run pushes everything.
pub fn sync_all_now() -> Result<usize, PhonekitError> {
    let dcim = dcim_dir();
    let marker = home().join(".hook-sync-marker");
    let cutoff = std::fs::metadata(&marker)
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let snap = scan(&dcim);
    let files = phonekit_domain::newer_than(&snap, cutoff);
    let count = files.len();
    if count > 0 {
        RsyncPhotoSync::from_config().sync(&dcim, &files)?;
    }
    std::fs::write(&marker, "")
        .map_err(|e| PhonekitError::Io(format!("write sync marker: {e}")))?;
    Ok(count)
}
