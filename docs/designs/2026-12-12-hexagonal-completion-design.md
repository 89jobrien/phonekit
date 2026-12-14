# Design: Hexagonal Completion

Issues: #1 (domain split), #2 (services from main), #3 (services from HTTP), #4 (ports), #5 (infra split), #6 (constructor injection), #7 (HTTP body read). Milestone: "Hexagonal completion".

## Context Map

### Files to Modify

| File                                            | Purpose                                   | Changes Needed                                                                                                                                 |
| ----------------------------------------------- | ----------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------- |
| `crates/phonekit-domain/src/lib.rs`             | All domain types/functions (62 pub items) | Split into `watch`/`battery`/`location`/`config`/`render`; re-export every item at crate root so `phonekit_domain::<item>` paths are unchanged |
| `crates/phonekit-domain/src/ports/mod.rs`       | Stub (today: TODO doc only)               | Real port traits (below)                                                                                                                       |
| `crates/phonekit-domain/src/services/mod.rs`    | Stub                                      | Service functions/types (below)                                                                                                                |
| `crates/phonekit-domain/src/render/mod.rs`      | Stub                                      | Receives rendering/form functions moved from lib.rs                                                                                            |
| `crates/phonekit-infra/src/lib.rs`              | All adapters (30 pub items)               | Split per system; new adapter structs; wrappers retained                                                                                       |
| `crates/phonekit-infra/src/http/mod.rs`         | Stub                                      | Real `HttpServer` + Content-Length request read                                                                                                |
| `crates/phonekit-infra/src/config_store/mod.rs` | Stub                                      | `FileConfigStore` adapter                                                                                                                      |
| `crates/phonekit/src/main.rs`                   | CLI dispatch                              | Wiring only: construct adapters, call services, print/apply results                                                                            |

### Dependencies (may need updates)

| File                                           | Relationship                                                                                                                                      |
| ---------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------- |
| `crates/phonekit-infra/src/lib.rs` (all)       | imports `phonekit_domain::*` — unaffected if root re-exports preserved                                                                            |
| `crates/phonekit/tests/integration_serve.rs`   | spawns binary; only affected via behaviour identity                                                                                               |
| `crates/phonekit-infra/tests/conformance_*.rs` | imports `TermuxBatteryProbe`, `RsyncPhotoSync` — updated for constructor (#6)                                                                     |
| `fuzz/fuzz_targets/*.rs`                       | imports `phonekit_domain::{parse_last_gpx_point, parse_config, parse_form, url_decode, parse_uptime_output, ...}` — paths preserved by re-exports |
| `crates/phonekit-mac/src/main.rs`              | no dependency on either crate; untouched                                                                                                          |

### Test Coverage

| Test                                 | Covers                                                                                       |
| ------------------------------------ | -------------------------------------------------------------------------------------------- |
| domain inline (25 tests)             | watch state machine, battery, geo, config, rendering — must pass unchanged through the split |
| infra inline (`toml_config_parsing`) | TOML→domain mapping; moves to `config_store` tests                                           |
| infra conformance stubs              | FakeProbe/FakeSync contracts; live arms blocked on #6                                        |

Gap flagged: `main.rs` orchestration and `handle_stream` have no tests today; the services extracted from them get unit tests in the same change (acceptance criteria on #2/#3).

### Reference Patterns

| File                                                                                   | Pattern to Follow                                                             |
| -------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------- |
| `phonekit-domain/src/lib.rs` `run_once<S: PhotoSync>`, `battery_line<P: BatteryProbe>` | Free function generic over one port; state in a struct (`WatchState`)         |
| domain tests `FakeProbe`/`FakeSync`                                                    | Hand-rolled test doubles at trait boundaries, `RefCell` call recording        |
| infra `tile_data`                                                                      | Temp-file + atomic rename for cache writes (config store copies this)         |
| infra `TomlConfig` structs                                                             | Infra-side (de)serialisation mapped to domain types, errors → `PhonekitError` |

### Risk

- [ ] `phonekit_domain` root paths are public API (fuzz + infra consume them): preserved by re-exports
- [ ] `RsyncPhotoSync` unit-struct → fielded struct breaks external literal construction: see Breaking Changes
- [ ] No persisted-format change: config file, history JSONL, audit.log formats unchanged
- [ ] CLI output unchanged: main.rs prints become print-of-service-result

## Goal

Complete the hexagonal split started by the workspace restructure: domain services own every business rule, five new ports cover the previously concrete infra seams, and adapters/mains only translate and wire.

## Approved Approach

Extract services-and-ports-with-consumers (the audits' recommended order): services first where rules are stranded today (main.rs, handle_stream), each port landing with the service that consumes it; module splits are behaviour-neutral and ride along.

## Crate Ownership

- **Owner crate**: `phonekit-domain` — services and ports are domain concepts; zero external dependencies preserved
- **Affected crates**: `phonekit-infra` (adapter structs + splits), `phonekit` (wiring only). `phonekit-mac` unaffected

## Public API

### Traits (in `phonekit_domain::ports`)

Existing ports move here from lib.rs and are re-exported at the crate root (`phonekit_domain::BatteryProbe` keeps working):

```rust
pub trait BatteryProbe {
    fn read(&self) -> Result<BatteryReading, PhonekitError>;
}

pub trait PhotoSync {
    fn sync(&self, root: &Path, files: &[PathBuf]) -> Result<(), PhonekitError>;
}

pub trait ConfigStore {
    fn load(&self) -> Result<PhonekitConfig, PhonekitError>;
    fn save(&self, cfg: &PhonekitConfig) -> Result<(), PhonekitError>;
}

pub trait DirectoryScanner {
    fn scan(&self, root: &Path) -> Snapshot;
}

pub trait ExifExtractor {
    fn extract(&self, path: &Path) -> ExifInfo;
}

pub trait LocationHistory {
    fn latest(&self) -> Option<LocationFix>;
    fn history(&self) -> Vec<LocationFix>;
    fn append(&self, fix: &LocationFix) -> Result<(), PhonekitError>;
}

pub trait StatusSource {
    fn snapshot(&self) -> StatusSnapshot;
}
```

Port contracts: `DirectoryScanner` never panics (unreadable entries skipped); `LocationHistory::append` is called only for non-duplicate fixes (service decides); `ConfigStore::load` error means "file exists but unparsable" — missing file is `Ok(PhonekitConfig::default())`, never conflated.

### Types (in `phonekit_domain::services`, except where noted)

```rust
// services/mod.rs
pub struct AlertEvent {
    pub kind: &'static str,
    pub detail: String,
}

pub struct IngestOutcome {
    pub recorded: bool,
    pub alerts: Vec<AlertEvent>,
}

pub struct RenamePlan {
    pub renames: Vec<(PathBuf, PathBuf)>,
    pub skipped_no_exif: usize,
}

pub struct BatteryPoll {
    pub reading: BatteryReading,
    pub alert: Option<&'static str>,
    pub skip_logs: bool,
}

// services/status.rs (assembled snapshot input; raw, un-derived)
pub struct StatusSnapshot {
    pub battery: Option<BatteryReading>,
    pub disk_use_pct: Option<u8>,
    pub uptime_secs: u64,
    pub generated_at: String,
    pub services: Vec<ServiceState>,
    pub syncthing: Option<SyncthingState>,
    pub thumb_cache_files: usize,
    pub tile_packs: Vec<String>,
    pub device_name: String,
    pub location: Option<LocationFix>,
    pub history: Vec<LocationFix>,
    pub now_epoch: u64,
    pub notes: Vec<String>,
    pub audit_tail: Vec<String>,
    pub battery_levels: Vec<u8>,
    pub battery_tail: Vec<String>,
}
```

`StatusReport`, `PhonekitConfig`, `LocationFix`, `ExifInfo`, `Snapshot` are unchanged existing types.

### Functions (in `phonekit_domain::services`)

```rust
// Pure policy (no ports)
pub fn dedupe_quarantine_candidates(
    groups: &[(String, Vec<String>)],
    dcim_prefix: &str,
) -> Vec<String>;

pub fn plan_renames<E: ExifExtractor>(
    snap: &Snapshot,
    dcim: &Path,
    exif: &E,
) -> RenamePlan;

pub fn apply_settings_form(
    cfg: &PhonekitConfig,
    fields: &[(String, String)],
) -> PhonekitConfig;

pub fn assemble_status(snapshot: StatusSnapshot) -> StatusReport;

pub fn battery_poll<P: BatteryProbe>(
    probe: &P,
    prev: Option<&BatteryReading>,
) -> Result<BatteryPoll, PhonekitError>;

pub fn format_index_entries<E: ExifExtractor>(
    dcim: &Path,
    entries: &[(PathBuf, u64)],
    exif: &E,
) -> Vec<String>;

// Stateful service over a port (the WatchState pattern)
pub struct OwnTracksIngest<H: LocationHistory> {
    history: H,
}

impl<H: LocationHistory> OwnTracksIngest<H> {
    pub fn new(history: H) -> Self;
    pub fn ingest(
        &self,
        fix: &LocationFix,
        cfg: &PhonekitConfig,
    ) -> Result<IngestOutcome, PhonekitError>;
}
```

Service notes:

- `plan_renames` builds the taken-name set from `snap` (the logic stranded in `run_rename_photos`), filters `is_image_path`, skips no-EXIF files into `skipped_no_exif`. Applying the plan is an infra effect (below), not domain.
- `apply_settings_form` is the exact `/settings` POST rule set: blank device_name → `None`, `valid_quiet_secs` clamp, tile toggle, geofence lat/lon pairing (both present and in-range, else unchanged/cleared per current handler semantics), radius clamp 50..=100_000.
- `OwnTracksIngest::ingest` encapsulates: load last fix via port, `is_duplicate_fix` → skip append; else append; `valid_geofence` + `geofence_transition` → `AlertEvent`s in the outcome. Writing alert files/audit lines stays in the HTTP adapter.
- `assemble_status` owns today's `gather_status` derivations: location age, `trip_miles`, `driving_label`. Everything else is copied from the snapshot verbatim.
- `battery_poll` packages the already-pure `battery_alert` + `duty_skip_logs` decisions into one call for the watch loop. Loop, sleep, printing, and file appends stay in the composition root — they are the driver, not rules.

### Adapters (in `phonekit-infra`)

```rust
// config_store/mod.rs
pub struct FileConfigStore {
    toml_path: PathBuf,
    legacy_path: PathBuf,
}
impl FileConfigStore {
    pub fn new(toml_path: PathBuf, legacy_path: PathBuf) -> Self;
}
impl ConfigStore for FileConfigStore { /* load: TOML, Err if unparsable; save: temp+rename */ }

// rsync/mod.rs — was unit struct
pub struct RsyncPhotoSync {
    pub mac_host: String,
    pub mac_key: String,
    pub dest: String,
}
impl RsyncPhotoSync {
    pub fn new(mac_host: String, mac_key: String, dest: String) -> Self;
}
impl PhotoSync for RsyncPhotoSync { /* existing rsync logic, injected fields */ }

// scan/mod.rs, exif/mod.rs, location/mod.rs, status/mod.rs
pub struct FilesystemScanner;
impl DirectoryScanner for FilesystemScanner { /* existing scan() body */ }

pub struct KamadakExifExtractor;
impl ExifExtractor for KamadakExifExtractor { /* existing extract_exif() body */ }

pub struct FileLocationHistory {
    home: PathBuf,
}
impl FileLocationHistory {
    pub fn new(home: PathBuf) -> Self;
}
impl LocationHistory for FileLocationHistory { /* latest/history/append over existing files */ }

pub struct TermuxStatusSource {
    home: PathBuf,
}
impl TermuxStatusSource {
    pub fn new(home: PathBuf) -> Self;
}
impl StatusSource for TermuxStatusSource { /* all existing gather_status probe calls, no derivation */ }

// fs/mod.rs
pub fn apply_rename_plan(plan: &RenamePlan) -> Result<usize, PhonekitError>;

// http/mod.rs — concrete adapters only (no generics; see Alternatives)
pub struct HttpServer {
    config: FileConfigStore,
    history: FileLocationHistory,
    status: TermuxStatusSource,
    battery: TermuxBatteryProbe,
    addr: String,
    home: PathBuf,
}
impl HttpServer {
    pub fn new(
        config: FileConfigStore,
        history: FileLocationHistory,
        status: TermuxStatusSource,
        battery: TermuxBatteryProbe,
        addr: String,
        home: PathBuf,
    ) -> Self;
    pub fn serve(&self) -> Result<(), PhonekitError>;
}
```

Retained wrappers (non-breaking, removed only in a later major): free functions `scan`, `extract_exif`, `read_config`, `write_config`, `serve`, `gather_status` — each delegates to the struct above with default construction and is marked deprecated-in-docs (crate convention: no `#[deprecated]` attribute, to avoid `-D warnings` failures at internal call sites before they migrate).

`HttpServer` internal (not pub): `read_request(stream: &mut TcpStream) -> Option<String>` — reads to end-of-headers, then exactly `Content-Length` bytes, hard cap 65_536, existing 2 s read timeout.

`TermuxBatteryProbe` remains a unit struct: it has no configuration (binary name is fixed by Termux).

### Domain/internal module split (final layout)

```text
phonekit-domain/src/
  lib.rs        re-exports only + PhonekitError
  ports/mod.rs  BatteryProbe, PhotoSync, ConfigStore, DirectoryScanner,
                ExifExtractor, LocationHistory, StatusSource
  watch/mod.rs  Snapshot, WatchState, run_once, newer_than
  battery/mod.rs  readings/enums, format_battery_line, battery_line,
                battery_alert, duty_*, parse_battery_levels
  location/mod.rs LocationFix, GPX parse, haversine_mi, trip_miles,
                compass16, driving_label, geofence, is_duplicate_fix,
                checkin filename/render helpers
  config/mod.rs PhonekitConfig, parse_config, valid_quiet_secs,
                valid_geofence
  render/mod.rs all render_*/format_* presentation + url_decode/parse_form
  services/mod.rs + services/status.rs   (above)
  kani_proofs.rs (testing design; untouched here except module path)
phonekit-infra/src/
  lib.rs        re-exports + shared home()/timestamp()
  rsync/mod.rs  termux/mod.rs  exif/mod.rs  scan/mod.rs (hashing/moves/rotation)
  http/mod.rs   config_store/mod.rs  tiles/mod.rs  location/mod.rs
  status/mod.rs  ops/mod.rs (git backup, logship, bwtest, QR, storage rows)
```

Every currently-`pub` item is re-exported from its crate root, so all existing downstream paths compile unchanged. Internal cross-references use the new module paths.

## Data Flow

1. **Watch**: `FilesystemScanner::scan` → `WatchState::observe`/`run_once` → `RsyncPhotoSync::sync` (injected host/key/dest) → `format_index_entries` lines appended by main.
2. **Dedupe**: infra `hash_dupes` → `dedupe_groups` → `dedupe_quarantine_candidates` → infra `move_to_quarantine`.
3. **Rename**: `FilesystemScanner::scan` → `plan_renames` (with `KamadakExifExtractor`) → print plan; `--apply` → `apply_rename_plan`.
4. **Status**: `TermuxStatusSource::snapshot` → `assemble_status` → existing `render_status_*` (render module).
5. **OwnTracks POST**: HTTP parse → `OwnTracksIngest::ingest` (reads/appends via `FileLocationHistory`) → outcome alerts written by adapter (`write_alert` + audit).
6. **Settings POST**: form fields → `apply_settings_form` → `FileConfigStore::save`.
7. **Config load**: `FileConfigStore::load` — TOML parse error is `Err`, surfaced to caller (handler logs + 500), never silently legacy/default.

## Hexagonal Boundaries

- **Ports**: `BatteryProbe`, `PhotoSync`, `ConfigStore`, `DirectoryScanner`, `ExifExtractor`, `LocationHistory`, `StatusSource` — `phonekit_domain::ports`
- **Adapters**: `TermuxBatteryProbe`, `RsyncPhotoSync`, `FileConfigStore`, `FilesystemScanner`, `KamadakExifExtractor`, `FileLocationHistory`, `TermuxStatusSource` — `phonekit_infra::<system>`
- **Driving adapter**: `HttpServer`; **driven driver**: CLI dispatch in `crates/phonekit/src/main.rs`
- **Services**: `phonekit_domain::services` (generic only over `LocationHistory`/`ExifExtractor`/`BatteryProbe` — max 1 generic param per item, matching `run_once`)

## Out of Scope

- Testing-dimension work (milestone 2 design): proptest/fuzz/Kani/conformance/integration content, except keeping existing test paths compiling
- Edition 2024 bump, Cargo.lock regeneration, deny/insta CI jobs (milestone 3 design)
- Any CLI output, HTTP route, config-file, history-file, or audit format change
- `phonekit-mac` changes beyond what already landed in the workspace branch
- Removing the retained wrapper free functions (separate later issue)

## Alternatives Considered (rejected)

- **Ports for everything up-front** — rejected: single-implementation Termux daemon; trait-per-function is speculative abstraction. Ports land with their consuming service (issue #4 acceptance gate).
- **Generic `HttpServer<C, H, S, B>` over four ports** — rejected: 4 generics is the generic-explosion smell from the SOLID reference; there is exactly one impl per port in production, and testability comes from binary-spawn integration tests, not fake servers.
- **Extract the whole watch loop into a domain `run_watch_loop`** — rejected: the loop is driver mechanics (sleep/print/append) with injected clock/sleep/sink ports invented solely for it. Chosen: extract only the decision kernels (`battery_poll`, `format_index_entries`); the loop stays in the composition root where drivers belong.
- **`AlertSink`/`AuditLog` ports for geofence alerts** — rejected (YAGNI): `IngestOutcome.alerts` returns the decision; the adapter performs the writes with existing `write_alert`/audit helpers. Add ports only if a second sink appears.
- **Flat `<name>.rs` files instead of `<name>/mod.rs` directories** — rejected per owner convention (joe-conventions: directory `mod.rs` layout is the confirmed preference; the SOLID skill's flat layout is the generic default it overrides).
- **Break `RsyncPhotoSync` unit struct with no wrapper** — rejected: retain no wrapper for the struct itself (call sites are in-repo only: main.rs + `sync_all_now`), but wrappers retained for the high-fan-out free functions (`scan`, `read_config`, …). One breaking change, enumerated below.

## Risk

- [ ] Breaking API changes: **yes, one** — `phonekit_infra::RsyncPhotoSync` unit struct becomes a fielded struct (in-repo call sites: `crates/phonekit/src/main.rs`, infra `sync_all_now`). Semver: 0.x crate, minor bump. All other paths preserved via re-exports/wrappers
- [ ] New external dependency: **no**
- [ ] Feature flag required: **no**
- [ ] Behaviour risk concentrates in `apply_settings_form` / `OwnTracksIngest` transcription: mitigated by unit tests written against current handler behaviour first (characterisation), per acceptance criteria on #2/#3
