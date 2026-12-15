//! Port traits beyond the two that exist today.
//!
//! Existing ports (still declared in lib.rs, move here during the
//! module split): `BatteryProbe`, `PhotoSync` — single-method,
//! intent-named, implemented by phonekit-infra adapters.
//!
//! TODO(solid/ports): one candidate left. Add it only where a second
//! implementation or a test double is actually needed — this is a
//! single-implementation Termux daemon, so a trait per infra free
//! function would be premature abstraction (joe-conventions:
//! duplication over speculative abstraction).
//!
//! - ConfigStore: `load() -> PhonekitConfig`, `save(&PhonekitConfig)`.
//!   Replaces infra free functions `read_config`/`write_config` and
//!   their 59 call-site re-reads of disk/env. Also the seam that makes
//!   TOML parse failures visible instead of silently falling back
//!   (see phonekit-infra config_store stub and issue #6).
//!
//! ```ignore
//! pub trait ConfigStore {
//!     fn load(&self) -> Result<PhonekitConfig, PhonekitError>;
//!     fn save(&self, cfg: &PhonekitConfig) -> Result<(), PhonekitError>;
//! }
//! ```

use crate::services::StatusSnapshot;
use crate::{ExifInfo, LocationFix, PhonekitError, Snapshot};
use std::path::Path;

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
