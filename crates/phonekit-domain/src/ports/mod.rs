//! Port traits beyond the two that exist today.
//!
//! Existing ports (still declared in lib.rs, move here during the
//! module split): `BatteryProbe`, `PhotoSync` — single-method,
//! intent-named, implemented by phonekit-infra adapters.
//!
//! TODO(solid/ports): add only the ports below, and only where a
//! second implementation or a test double is actually needed.
//! This is a single-implementation Termux daemon; a trait per infra
//! free function would be premature abstraction (joe-conventions:
//! duplication over speculative abstraction). Candidates, in order:
//!
//! - ConfigStore: `load() -> PhonekitConfig`, `save(&PhonekitConfig)`.
//!   Replaces infra free functions `read_config`/`write_config` and
//!   their 59 call-site re-reads of disk/env. Also the seam that makes
//!   TOML parse failures visible instead of silently falling back
//!   (see phonekit-infra config_store stub).
//! - DirectoryScanner: `scan(root) -> Snapshot`. Replaces infra `scan`;
//!   unlocks unit tests for watch/index/gallery without a real DCIM.
//!   Contract: recursive path -> (size, modified); unreadable entries
//!   skipped, never panics.
//! - LocationHistory: `latest() -> Option<LocationFix>`,
//!   `history() -> Vec<LocationFix>`, `append(&LocationFix)`.
//!   Replaces infra `latest_location`/`load_history` and the
//!   OwnTracks persistence rules currently inside the HTTP handler.
//! - StatusSource: raw probe values for status assembly (battery,
//!   disk, uptime, services, syncthing, tile packs), so the
//!   derivations (trip miles, driving label, location age) can move
//!   into services::StatusAssembler (see services stub).
//!
//! Sketch shapes (do not implement until the service that consumes
//! each port is extracted — ports follow consumers, not vice versa):
//!
//! ```ignore
//! pub trait ConfigStore {
//!     fn load(&self) -> Result<PhonekitConfig, PhonekitError>;
//!     fn save(&self, cfg: &PhonekitConfig) -> Result<(), PhonekitError>;
//! }
//! pub trait DirectoryScanner {
//!     fn scan(&self, root: &Path) -> Snapshot;
//! }
//! ```

use crate::{ExifInfo, LocationFix, PhonekitError};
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
