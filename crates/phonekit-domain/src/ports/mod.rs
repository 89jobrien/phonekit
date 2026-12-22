//! Port traits beyond the two that exist today.
//!
//! Existing ports (still declared in lib.rs, move here during the
//! module split): `BatteryProbe`, `PhotoSync` — single-method,
//! intent-named, implemented by phonekit-infra adapters.
//!
//! Add ports only where a second implementation or a test double is
//! actually needed: this is a single-implementation Termux daemon, so
//! a trait per infra free function would be premature abstraction
//! (joe-conventions: duplication over speculative abstraction).

use crate::BatteryReading;
use crate::services::StatusSnapshot;
use crate::{LocationFix, PhonekitConfig, PhonekitError, Snapshot};
use std::path::{Path, PathBuf};

/// Reads image metadata. Adapter: `phonekit_infra::KamadakExifExtractor`.
pub trait ExifExtractor {
    fn extract(&self, path: &Path) -> ExifInfo;
}

/// Reads and appends the location history. Adapter:
/// `phonekit_infra::FileLocationHistory`.
pub trait LocationHistory {
    fn latest(&self) -> Option<LocationFix>;
    fn history(&self) -> Vec<LocationFix>;
    fn append(&self, fix: &LocationFix) -> Result<(), PhonekitError>;
}

/// Recursively lists a directory tree as path -> (size, modified).
/// Contract: unreadable entries are skipped, never panics.
/// Adapter: `phonekit_infra::FilesystemScanner`.
pub trait DirectoryScanner {
    fn scan(&self, root: &Path) -> Snapshot;
}

/// Collects raw status inputs; derivations (location age, trip miles,
/// driving label) are `services::assemble_status`.
/// Adapter: `phonekit_infra::TermuxStatusSource`.
pub trait StatusSource {
    fn snapshot(&self) -> StatusSnapshot;
}

/// Loads and saves the phone config. Adapter:
/// `phonekit_infra::FileConfigStore`. Contract: a missing file is
/// `Ok(default)`; a file that exists but does not parse is `Err` (never
/// silently conflated).
pub trait ConfigStore {
    fn load(&self) -> Result<PhonekitConfig, PhonekitError>;
    fn save(&self, cfg: &PhonekitConfig) -> Result<(), PhonekitError>;
}
pub trait BatteryProbe {
    fn read(&self) -> Result<BatteryReading, PhonekitError>;
}

pub trait PhotoSync {
    fn sync(&self, root: &Path, files: &[PathBuf]) -> Result<(), PhonekitError>;
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExifInfo {
    pub datetime_original: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl ExifInfo {
    pub fn empty() -> Self {
        ExifInfo {
            datetime_original: None,
            width: None,
            height: None,
        }
    }
}
