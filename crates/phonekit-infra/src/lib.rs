//! phonekit infrastructure adapters.
//!
//! One adapter per external system, one module each (directory style):
//! - bringup: `phonekit up` (wake-lock + runsvdir + sv up + healthz)
//! - rsync: RsyncPhotoSync + rsync_to_mac (+ mac host/key/dest)
//! - termux: TermuxBatteryProbe (battery), clipboard get/set, location poll
//! - exif: extract_exif (kamadak-exif behind ExifExtractor port)
//! - fs: scan, append_line, hashing, quarantine moves, rotation, audit log
//! - http: serve + handle_stream (see http/mod.rs)
//! - config_store: read_config/write_config TOML+legacy (see stub)
//! - dotfiles: snapshot manifest/observe/apply/export for bootstrap
//! - tiles: mbtiles lookup, tile cache/fetch, content-type sniffing
//! - location: latest_location (OwnTracks file + GPX tail), history
//! - ops: git_backup, ship_logs, bwtest, make_qr_png, storage_rows, net
//! - status: gather_status probe collection (assembly lives in
//!   domain `services::assemble_status`)
//!
//! This file keeps the shared `home`/`timestamp`/`dcim_dir`/`notes_dir`
//! helpers and re-exports every moved item, so the public API of
//! phonekit-infra is unchanged.
//!
//! TODO(solid/di): adapters must take configuration via constructor,
//! not re-read files/env per call. Today `mac_host()`/`mac_key()`/
//! `serve_addr()` call `read_config()` on every use and `RsyncPhotoSync`
//! is a unit struct reaching global state inside `sync()`. Target:
//! `RsyncPhotoSync::new(mac_host, mac_key, dest)` built once in the
//! composition root (crates/phonekit/src/main.rs). Blocked-by
//! relationship: conformance live tests for PhotoSync need this first.
pub mod bringup;
pub mod config_store;
pub mod dotfiles;
pub mod exif;
pub mod fs;
pub mod http;
pub mod location;
pub mod location_store;
pub mod ops;
pub mod rsync;
pub mod status;
pub mod termux;
pub mod tiles;

pub use bringup::bring_up;
pub use config_store::{read_config, write_config};
pub use dotfiles::{
    bootstrap, default_dotfiles_root, dotfiles_export, dotfiles_status, Dotfiles, ExportReport,
    Manifest, PathRecord, PathsManifest,
};
pub use exif::{extract_exif, KamadakExifExtractor};
pub use fs::{
    append_line, dir_total_bytes, hash_dupes, move_to_quarantine, rotate_if_large, scan,
    write_alert, FilesystemScanner,
};
pub use http::{gallery_entries, render_note_at, serve};
pub use location::{latest_location, FileLocationHistory};
pub use ops::{bwtest, git_backup, make_qr_png, net_addrs, ship_logs, storage_rows};
pub use rsync::{rsync_to_mac, sync_all_now, RsyncPhotoSync};
pub use status::{gather_status, TermuxStatusSource};
pub use termux::{clipboard_get, clipboard_set, poll_termux_location, TermuxBatteryProbe};

// Cross-module internals: not part of the public API.
pub(crate) use config_store::{default_config_store, device_name};
pub(crate) use fs::{append_audit, audit_tail, list_relative_files, read_tail_text};
pub(crate) use location::{fix_from_owntracks_value, load_history_from};
pub(crate) use ops::mac_backup_dir;
pub(crate) use tiles::{tile_data, tile_pack_names};

use phonekit_domain::PhonekitError;
use std::path::PathBuf;
use std::process::Command;

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/data/data/com.termux/files/home"))
}

pub fn timestamp() -> Result<String, PhonekitError> {
    let output = Command::new("date")
        .arg("+%Y-%m-%dT%H:%M:%S%z")
        .output()
        .map_err(|e| PhonekitError::Io(format!("date: {e}")))?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub fn dcim_dir() -> PathBuf {
    home().join("storage").join("shared").join("DCIM")
}

pub fn notes_dir() -> PathBuf {
    home().join("storage").join("shared").join("Notes")
}
