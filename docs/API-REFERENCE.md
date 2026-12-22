# API Reference

Public surface of the two library crates at `develop`. `phonekit` and `phonekit-mac` are
binaries; their surface is the CLI, documented in their READMEs. Every item below was
extracted from the source and is re-exported at its crate root (`phonekit_domain::<item>`,
`phonekit_infra::<item>`), so module paths are a detail of organization, not of use.

Conventions: `PhonekitError` is the shared error type; `Snapshot` is
`HashMap<PathBuf, (u64, SystemTime)>` (size, modified); all functions are pure unless noted
"adapter" or "effect".

## Machine check

`docs/public-api/phonekit-domain.txt` and `docs/public-api/phonekit-infra.txt` are
`cargo public-api --simplified` baselines generated with the pinned nightly
`nightly-2026-08-21` (rustdoc JSON output changes between nightlies, so the pin matters).
The CI `api` job regenerates the surface and fails on any diff against them. After an
intended surface change, regenerate both baselines and update this reference in the same
commit:

```sh
RUSTUP_TOOLCHAIN=nightly-2026-08-21 cargo public-api -p phonekit-domain --simplified --color never > docs/public-api/phonekit-domain.txt
RUSTUP_TOOLCHAIN=nightly-2026-08-21 cargo public-api -p phonekit-infra --simplified --color never > docs/public-api/phonekit-infra.txt
```

## phonekit-domain

### crate root (`src/lib.rs`)

| Item            | Purpose                                                      |
| --------------- | ------------------------------------------------------------ |
| `PhonekitError` | Error enum (`Io`, `Probe`, `Sync`, …) shared by every crate. |

### `watch`

| Item                                                                                                                                               | Purpose                                                                                      |
| -------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------- |
| `type Snapshot = HashMap<PathBuf, (u64, SystemTime)>`                                                                                              | File map from a directory scan: size + modified time.                                        |
| `struct WatchState`                                                                                                                                | Polling state machine for the DCIM watcher (FUSE storage makes inotify unreliable).          |
| `WatchState::new(quiet: Duration) -> Self`                                                                                                         | New state with the quiet period.                                                             |
| `WatchState::prime(&mut self, snap: Snapshot)`                                                                                                     | Seed the baseline so pre-existing files are not re-synced.                                   |
| `WatchState::observe(&mut self, snap: Snapshot, now: SystemTime) -> Vec<PathBuf>`                                                                  | Feed one poll; returns files to sync once the snapshot has been stable for the quiet period. |
| `fn run_once<S: PhotoSync>(state: &mut WatchState, sync: &S, root: &Path, snap: Snapshot, now: SystemTime) -> Result<Vec<PathBuf>, PhonekitError>` | One watcher poll: observe, then sync the due files through the port.                         |
| `fn newer_than(snap: &Snapshot, cutoff: SystemTime) -> Vec<PathBuf>`                                                                               | Files modified after `cutoff`, sorted (incremental hook-sync filter).                        |

### `battery`

| Item                                                                                            | Purpose                                                           |
| ----------------------------------------------------------------------------------------------- | ----------------------------------------------------------------- |
| `enum ChargeStatus`                                                                             | Charging / discharging / … from Termux `status`.                  |
| `enum BatteryHealth`                                                                            | Health from Termux `health`.                                      |
| `struct BatteryReading { percentage, status, health }`                                          | One battery sample.                                               |
| `fn format_battery_line(reading: &BatteryReading, timestamp: &str) -> String`                   | The one-line log format.                                          |
| `fn battery_line<P: BatteryProbe>(probe: &P, timestamp: &str) -> Result<String, PhonekitError>` | Read the probe and format a line.                                 |
| `fn battery_alert(prev: &BatteryReading, cur: &BatteryReading) -> Option<&'static str>`         | Threshold crossings worth surfacing on the Mac.                   |
| `fn duty_poll_secs(battery: Option<&BatteryReading>) -> u64`                                    | Watch-loop poll interval; stretches when discharging low.         |
| `fn duty_skip_logs(battery: &BatteryReading) -> bool`                                           | At critical charge, skip hourly log writes (alerts keep working). |
| `fn parse_battery_levels(text: &str) -> Vec<u8>`                                                | Percentages from a `battery.log` tail (sparkline input).          |

### `location`

| Item                                                                                               | Purpose                                                               |
| -------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------- |
| `struct LocationFix`                                                                               | One fix: lat, lon, time string, epoch, speed, course.                 |
| `fn parse_last_gpx_point(text: &str) -> Option<LocationFix>`                                       | Last track point from GPS Logger GPX text.                            |
| `fn parse_iso8601_epoch(text: &str) -> Option<u64>`                                                | ISO-8601 → epoch; hand-rolled (no date dependency).                   |
| `fn parse_termux_location(text: &str) -> Option<LocationFix>`                                      | `termux-location` JSON → fix; rejects the API stub notice.            |
| `fn newest_fix(live: Option<LocationFix>, gpx: Option<LocationFix>) -> Option<LocationFix>`        | Freshest of OwnTracks-file vs GPX (never lets a replayed fix shadow). |
| `fn is_stale_fix(existing_tst: Option<u64>, incoming_tst: Option<u64>) -> bool`                    | True when an incoming fix would rewind the stored one.                |
| `fn map_tile(lat: f64, lon: f64, zoom: u32) -> (u32, u32, f64, f64)`                               | Slippy-map tile coordinates + fractional position.                    |
| `fn valid_tile(zoom: u32, x: u32, y: u32) -> bool`                                                 | Tile coordinate bounds check.                                         |
| `fn haversine_mi(lat1, lon1, lat2, lon2) -> f64`                                                   | Great-circle distance in miles.                                       |
| `fn trip_miles(fixes: &[LocationFix], now_epoch: u64) -> (f64, f64)`                               | (miles driven today UTC, total miles) over timestamped fixes.         |
| `fn compass16(deg: f64) -> &'static str`                                                           | 16-point compass label.                                               |
| `fn driving_label(fix: &LocationFix, age_secs: Option<u64>) -> Option<String>`                     | "Driving 60 mph E"-style label, or None when stationary/stale.        |
| `fn checkin_filename(timestamp: &str) -> String`                                                   | Filename for a check-in note.                                         |
| `fn render_checkin_md(timestamp, text, fix) -> String`                                             | Check-in markdown with optional geo stamp.                            |
| `fn geofence_transition(prev, cur, center_lat, center_lon, radius_m: u64) -> Option<&'static str>` | "geofence-arrived"/"geofence-left" on a boundary crossing.            |
| `fn is_duplicate_fix(prev: &LocationFix, cur: &LocationFix) -> bool`                               | Stationary near-duplicates (within 100 ft) are not recorded.          |

### `config`

| Item                                                                 | Purpose                                                 |
| -------------------------------------------------------------------- | ------------------------------------------------------- |
| `struct PhonekitConfig`                                              | All settings; every field optional (`Default` = unset). |
| `fn parse_config(text: &str) -> PhonekitConfig`                      | Legacy key=value parser (`#` comments ignored).         |
| `fn valid_quiet_secs(v: u64) -> u64`                                 | Clamp to 5..=3600.                                      |
| `fn valid_refresh_secs(v: u64) -> u64`                               | Clamp to 5..=3600 (status-page auto-refresh).           |
| `fn valid_geofence(cfg: &PhonekitConfig) -> Option<(f64, f64, u64)>` | (lat, lon, radius) when fully configured and in range.  |

### `render`

All pure string functions; no I/O.

| Item                                                                              | Purpose                                         |
| --------------------------------------------------------------------------------- | ----------------------------------------------- |
| `fn format_uptime(secs: u64) -> String`                                           | Human uptime.                                   |
| `fn parse_uptime_output(text: &str) -> u64`                                       | Seconds from `uptime` output.                   |
| `fn is_image_path(path: &Path) -> bool`                                           | Image extension check (jpg/jpeg/png/heic/webp). |
| `fn format_index_line(rel: &str, size: u64, info: &ExifInfo) -> String`           | One `photo-index.jsonl` line.                   |
| `fn format_netinfo_line(timestamp: &str, addrs: &[(String, String)]) -> String`   | `netinfo.log` line.                             |
| `fn format_storage_report(rows: &[(String, u64)]) -> String`                      | Storage report text.                            |
| `fn render_battery_json(reading: &BatteryReading) -> String`                      | Battery JSON for the hook.                      |
| `fn format_dedupe_report(groups: &[(String, Vec<String>)]) -> String`             | Human dedupe report.                            |
| `fn render_gallery_html(entries: &[String]) -> String`                            | Gallery page.                                   |
| `fn format_bwtest_line(timestamp: &str, bytes: u64, elapsed_secs: f64) -> String` | Bandwidth-test log line.                        |
| `fn render_status_json(report: &StatusReport) -> String`                          | `/status.json`.                                 |
| `fn render_status_text(report: &StatusReport) -> String`                          | Plain-text status (`phonekit status`).          |
| `fn render_location_json(fix: &LocationFix) -> String`                            | Location JSON.                                  |
| `fn format_age(secs: u64) -> String`                                              | "3m", "2h 5m"-style age.                        |
| `fn render_map_html(fix: &LocationFix) -> String`                                 | Static map fragment.                            |
| `fn url_decode(s: &str) -> String`                                                | Percent/form decoding.                          |
| `fn parse_form(body: &str) -> Vec<(String, String)>`                              | `application/x-www-form-urlencoded` → fields.   |
| `fn render_settings_html(cfg: &PhonekitConfig, saved: bool) -> String`            | `/settings` page.                               |
| `fn render_battery_sparkline(levels: &[u8], width: u32, height: u32) -> String`   | Inline SVG sparkline.                           |
| `fn render_interactive_map_html(fix: Option<&LocationFix>) -> String`             | `/map` page.                                    |
| `fn escape_html(s: &str) -> String`                                               | HTML escaping.                                  |
| `fn md_notes(paths: &[String]) -> Vec<String>`                                    | Note list entries from relative paths.          |
| `fn render_status_html(report: &StatusReport) -> String`                          | `/` status page.                                |

### `ports`

| Item                        | Purpose                                                                                  |
| --------------------------- | ---------------------------------------------------------------------------------------- |
| `trait ExifExtractor`       | Read image metadata. Adapter: `KamadakExifExtractor`.                                    |
| `trait LocationHistory`     | `latest`, `history`, `append` over the location history. Adapter: `FileLocationHistory`. |
| `trait DirectoryScanner`    | `scan(root) -> Snapshot`; contract: unreadable entries skipped, never panics.            |
| `trait StatusSource`        | `snapshot() -> StatusSnapshot` raw probes; derivations are `assemble_status`.            |
| `trait ConfigStore`         | `load` (missing = Ok(default), unparsable = Err) and `save`.                             |
| `trait BatteryProbe`        | `read() -> Result<BatteryReading, PhonekitError>`.                                       |
| `trait PhotoSync`           | `sync(root, files)`.                                                                     |
| `struct ExifInfo`           | Extracted metadata (datetime_original, width, height).                                   |
| `ExifInfo::empty() -> Self` | No metadata.                                                                             |

### `services`

| Item                                                                                                               | Purpose                                                                 |
| ------------------------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------- |
| `struct RenamePlan`                                                                                                | Planned renames plus images skipped for missing EXIF dates.             |
| `struct BatteryPoll`                                                                                               | One watch-loop sample: reading, alert, skip-logs decision.              |
| `struct AlertEvent`                                                                                                | One geofence alert decision (`kind`, `detail`); the adapter writes it.  |
| `struct IngestOutcome`                                                                                             | Result of one OwnTracks ingest: `recorded` flag + alerts.               |
| `fn dedupe_quarantine_candidates(groups, dcim_prefix) -> Vec<String>`                                              | DCIM-only quarantine policy (keeper per hash stays).                    |
| `fn plan_renames<E: ExifExtractor>(snap: &Snapshot, dcim: &Path, exif: &E) -> RenamePlan`                          | Collision-aware EXIF-date rename planning; applying is an infra effect. |
| `fn format_index_entries<E: ExifExtractor>(dcim, entries: &[(PathBuf, u64)], exif: &E) -> Vec<String>`             | `photo-index.jsonl` lines for image entries.                            |
| `fn battery_poll<P: BatteryProbe>(probe: &P, prev: Option<&BatteryReading>) -> Result<BatteryPoll, PhonekitError>` | Read the probe, decide alert + skip-logs.                               |
| `struct OwnTracksIngest<H: LocationHistory>`                                                                       | Ingest one fix: dedupe, append, geofence alerts.                        |
| `OwnTracksIngest::new(history: H) -> Self`                                                                         | Constructor.                                                            |
| `OwnTracksIngest::ingest(&self, fix, cfg) -> Result<IngestOutcome, PhonekitError>`                                 | The ingest decision (writes stay in the adapter).                       |
| `fn apply_settings_form(cfg: &PhonekitConfig, fields) -> PhonekitConfig`                                           | Pure `/settings` POST rule set (clamps, geofence pairing).              |
| `fn dedupe_groups(by_hash: &HashMap<String, Vec<String>>) -> Vec<(String, Vec<String>)>`                           | Hash groups with ≥2 paths, sorted.                                      |
| `fn rename_target(datetime: &str, ext: &str, taken: &mut HashSet<String>) -> String`                               | Next free `YYYYmmdd_HHMMSS[_n].ext`; inserts into `taken`.              |
| `fn quarantine_candidates(groups) -> Vec<String>`                                                                  | Keeper per group = shortest path; the rest are candidates.              |

### `services::status`

| Item                                                           | Purpose                                                           |
| -------------------------------------------------------------- | ----------------------------------------------------------------- |
| `struct StatusSnapshot`                                        | Raw probe values; no derivation.                                  |
| `fn assemble_status(snapshot: StatusSnapshot) -> StatusReport` | Derives location age, trip miles, driving label; copies the rest. |
| `struct ServiceState`                                          | One supervised service: name + running.                           |
| `struct SyncthingState`                                        | local/global/need file counts.                                    |
| `struct StatusReport`                                          | What every status renderer consumes.                              |

### `services::dotfiles`

| Item                                                                                                     | Purpose                                                                                                                      |
| -------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------- |
| `enum FileState`                                                                                         | `Identical`, `Missing`, `Different`, `WrongMode`.                                                                            |
| `struct FileEntry`                                                                                       | Source, target, mode, state for one manifest file.                                                                           |
| `struct RepoSpec`                                                                                        | Repo to clone: name, url, path (relative to $HOME), branch.                                                                  |
| `struct BootstrapState`                                                                                  | Observed phone state the planner consumes.                                                                                   |
| `enum BootstrapStep`                                                                                     | `InstallPackages`, `SetupStorage`, `CopyFile`, `RestoreSecrets`, `CloneRepo`, `RemoveDownFile`, `BringUp`, `PrintChecklist`. |
| `fn plan_bootstrap(state: &BootstrapState) -> Vec<BootstrapStep>`                                        | Ordered convergence steps (clones after secrets).                                                                            |
| `fn format_bootstrap_step(step: &BootstrapStep) -> String`                                               | Shell-like line per step (dry-run/executor parity).                                                                          |
| `fn summarize_drift(state: &BootstrapState) -> Vec<String>`                                              | `OK/MISSING/DIFF/MODE`, `PKG-MISSING`, `MISSING-REPO`, `DOWN`, `SECRETS-PENDING` lines.                                      |
| `fn review_gate_lines(previous: &BTreeMap<String, u64>, current: &BTreeMap<String, u64>) -> Vec<String>` | `NEW <path> (<size> bytes)` / `GONE <path>` sorted; size-only changes not reported.                                          |

### `location_record`

| Item                                                                              | Purpose                                                                      |
| --------------------------------------------------------------------------------- | ---------------------------------------------------------------------------- |
| `enum LocationSource`                                                             | Owntracks, Gpx, Termux, CoreLocation, IpGeo; replay of one source collapses. |
| `LocationSource::as_str(self) -> &'static str`                                    | Wire/DB tag.                                                                 |
| `LocationSource::parse_tag(s: &str) -> Option<Self>`                              | Tag → source (named to avoid `FromStr`).                                     |
| `struct LocationRecord`                                                           | One persisted fix: natural key id, source, device, ts, coords, raw JSON.     |
| `LocationRecord::id_for(source, ts_epoch, lat, lon) -> String`                    | Deterministic natural key (7 decimals ≈ 1 cm).                               |
| `LocationRecord::from_fix(fix, source, device) -> Option<Self>`                   | Timestamped fixes only; untimestamped rows are not persisted.                |
| `LocationRecord::to_fix(&self) -> LocationFix`                                    | Back to a fix.                                                               |
| `fn dedupe_fixes(fixes: &[LocationFix]) -> Vec<LocationFix>`                      | Collapse to fixes ≥100 ft apart (input sorted by timestamp).                 |
| `fn trip_miles_records(records: &[LocationRecord], now_epoch: u64) -> (f64, f64)` | Trip miles across sources by newest fix (never averages a stale track in).   |
| `const SCHEMA_SQL: &str`                                                          | The shared table/index schema (phone outbox + Mac canonical store).          |

## phonekit-infra

### crate root (`src/lib.rs`)

| Item                                              | Purpose                                      |
| ------------------------------------------------- | -------------------------------------------- |
| `fn home() -> PathBuf`                            | `$HOME` or the Termux default.               |
| `fn timestamp() -> Result<String, PhonekitError>` | Local `YYYY-MM-DDTHH:MM:SS±hhmm` via `date`. |
| `fn dcim_dir() -> PathBuf`                        | `~/storage/shared/DCIM`.                     |
| `fn notes_dir() -> PathBuf`                       | `~/storage/shared/Notes`.                    |

### `bringup`

| Item                                               | Purpose                                                    |
| -------------------------------------------------- | ---------------------------------------------------------- |
| `const WATCH_SERVICE: &str`                        | "phonekit-watch".                                          |
| `const SERVE_SERVICE: &str`                        | "phonekit-serve".                                          |
| `enum UpStep`                                      | WakeLock, StartRunsvdir, SvUp, SpawnService, VerifyHealth. |
| `struct UpState`                                   | Observed phone state the planner consumes.                 |
| `fn health_probe_addr(serve_addr: &str) -> String` | Wildcard binds mapped to loopback for probing.             |
| `fn plan_up(state: &UpState) -> Vec<UpStep>`       | Ordered bring-up steps for the observed state.             |
| `fn bring_up() -> Result<(), PhonekitError>`       | Effect: wake-lock, supervision, units, `/healthz` verify.  |

### `config_store`

| Item                                                                 | Purpose                                                     |
| -------------------------------------------------------------------- | ----------------------------------------------------------- |
| `fn parse_toml_config(text: &str) -> Option<PhonekitConfig>`         | TOML → domain config; None on parse error (caller decides). |
| `struct FileConfigStore`                                             | Adapter over `~/.phonekit.toml` + legacy `.conf`.           |
| `FileConfigStore::new(toml_path, legacy_path) -> Self`               | Constructor injection.                                      |
| `FileConfigStore::load_or_default(&self) -> PhonekitConfig`          | Wrapper semantics: broken TOML logged, defaults used.       |
| `fn read_config() -> PhonekitConfig`                                 | Legacy best-effort wrapper over the default store.          |
| `fn write_config(cfg: &PhonekitConfig) -> Result<(), PhonekitError>` | Save to the default store (atomic).                         |

### `dotfiles`

| Item                                                                                 | Purpose                                                                       |
| ------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------- |
| `const DEFAULT_DOTFILES_DIRNAME: &str`                                               | "phone-dotfiles".                                                             |
| `struct ManifestRepo`                                                                | One `[[repos]]` entry (`path` relative to $HOME; `branch` defaults to main).  |
| `struct ManifestSecrets`                                                             | `[secrets]`: bundle + pubkey paths.                                           |
| `struct Manifest`                                                                    | `manifest.toml`: denylist, repos, checklist, secrets.                         |
| `struct PathRecord`                                                                  | One paths entry: mode, sha256, size.                                          |
| `type PathsManifest = BTreeMap<String, PathRecord>`                                  | Generated `paths.toml` (`home/…`, `prefix/…` keys).                           |
| `fn default_dotfiles_root() -> PathBuf`                                              | `~/phone-dotfiles`.                                                           |
| `fn denied(rel: &str, deny: &[String]) -> bool`                                      | Denylist match: `dir/` prefix, `*.ext` suffix, else exact.                    |
| `struct Dotfiles`                                                                    | Adapter: constructor-injected root/home/prefix.                               |
| `Dotfiles::new(root, home, prefix) -> Self`                                          | Constructor.                                                                  |
| `Dotfiles::load_manifest(&self) -> Result<Manifest, PhonekitError>`                  | Parse `manifest.toml`.                                                        |
| `Dotfiles::load_paths(&self) -> Result<PathsManifest, PhonekitError>`                | Parse `paths.toml`; missing = empty map.                                      |
| `Dotfiles::observe(&self, manifest, paths) -> Result<BootstrapState, PhonekitError>` | Live snapshot: file states, packages, repos, down files, secrets.             |
| `Dotfiles::copy_file(source, target, mode) -> Result<(), PhonekitError>`             | Atomic copy with mode + rolling `.dotfiles-bak`.                              |
| `Dotfiles::apply(&self, manifest, steps) -> Result<(), PhonekitError>`               | Effect: execute the plan (convergent-only, never deletes).                    |
| `Dotfiles::restore_secrets(&self, manifest) -> Result<(), PhonekitError>`            | Decrypt `secrets.age` with the phone key and copy key material home.          |
| `struct ExportReport`                                                                | `written` paths + `review_lines`.                                             |
| `Dotfiles::export(&self, manifest) -> Result<ExportReport, PhonekitError>`           | Walk $HOME minus denylist → snapshot, paths, packages, secrets, review lines. |
| `Dotfiles::status_json(&self, state) -> String`                                      | Machine-readable drift for `phonekit-mac doctor`.                             |
| `fn bootstrap(root: PathBuf, dry_run: bool) -> Result<(), PhonekitError>`            | `phonekit bootstrap`: observe → plan → print or apply.                        |
| `fn dotfiles_status(root: PathBuf, json: bool) -> Result<String, PhonekitError>`     | `phonekit dotfiles status`.                                                   |
| `fn dotfiles_export(root: PathBuf) -> Result<ExportReport, PhonekitError>`           | `phonekit dotfiles export`.                                                   |

### `exif`

| Item                                       | Purpose                                                  |
| ------------------------------------------ | -------------------------------------------------------- |
| `fn extract_exif(path: &Path) -> ExifInfo` | EXIF date + dimensions (kamadak-exif); empty on failure. |
| `struct KamadakExifExtractor`              | Adapter for `ExifExtractor`.                             |

### `fs`

| Item                                                                             | Purpose                                                        |
| -------------------------------------------------------------------------------- | -------------------------------------------------------------- |
| `fn scan(root: &Path) -> Snapshot`                                               | Recursive snapshot (polling: inotify over FUSE is unreliable). |
| `struct FilesystemScanner`                                                       | Adapter for `DirectoryScanner`.                                |
| `fn append_line(path: &Path, line: &str) -> Result<(), PhonekitError>`           | Append with newline.                                           |
| `fn write_alert(kind: &str, detail: &str) -> Result<(), PhonekitError>`          | Alert file into the synced notes vault (`.alerts/`).           |
| `fn hash_dupes(roots: &[PathBuf]) -> HashMap<String, Vec<String>>`               | blake3 over size-colliding files → hash → paths.               |
| `fn rotate_if_large(path: &Path, max_bytes: u64) -> Result<bool, PhonekitError>` | Rotate one log; true when rotated.                             |
| `fn dir_total_bytes(path: &Path) -> u64`                                         | Recursive size.                                                |
| `fn move_to_quarantine(files: &[String]) -> Result<usize, PhonekitError>`        | Move duplicates to `Download/phonekit-quarantine/`.            |

### `http`

| Item                                                          | Purpose                                                                                        |
| ------------------------------------------------------------- | ---------------------------------------------------------------------------------------------- |
| `struct HttpServer`                                           | Driving adapter over injected config store, history, status source, battery probe, addr, home. |
| `HttpServer::new(...) -> Self`                                | Constructor (six injected fields).                                                             |
| `fn render_note_at(root: &Path, rel: &str) -> Option<String>` | Render one markdown note; canonicalized path must stay under root.                             |
| `fn gallery_entries() -> Vec<String>`                         | Newest-first image list from DCIM (max 60).                                                    |
| `fn serve() -> Result<(), PhonekitError>`                     | Wrapper: build the default server and serve.                                                   |
| `HttpServer::serve(&self) -> Result<(), PhonekitError>`       | Bind `serve_addr` and run the accept loop.                                                     |

Routes are documented in `docs/ARCHITECTURE.md` (read-only pages vs POST-only hooks).

### `location`

| Item                                              | Purpose                                                          |
| ------------------------------------------------- | ---------------------------------------------------------------- |
| `fn latest_location() -> Option<LocationFix>`     | Freshest of the OwnTracks file and GPX tail.                     |
| `struct FileLocationHistory`                      | Adapter for `LocationHistory` over OwnTracks JSONL under `home`. |
| `FileLocationHistory::new(home: PathBuf) -> Self` | Constructor.                                                     |

### `location_store`

| Item                                                                                              | Purpose                                                                 |
| ------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------- |
| `const MAC_INGEST_PORT: u16`                                                                      | 8401, the Mac ingest receiver port.                                     |
| `struct LocationStore`                                                                            | SQLite store (phone outbox or Mac canonical).                           |
| `LocationStore::open(path: &Path) -> Result<Self, PhonekitError>`                                 | Open/create + idempotent schema migration.                              |
| `LocationStore::insert(&self, rec, synced: bool) -> Result<bool, PhonekitError>`                  | INSERT OR IGNORE; true when the row was new.                            |
| `LocationStore::count(&self) -> Result<usize, PhonekitError>`                                     | Row count.                                                              |
| `LocationStore::latest(&self) -> Result<Option<LocationRecord>, PhonekitError>`                   | Newest row.                                                             |
| `LocationStore::latest_by_source(&self, source) -> Result<Option<LocationRecord>, PhonekitError>` | Newest row for one source.                                              |
| `LocationStore::history(&self, limit: usize) -> Result<Vec<LocationRecord>, PhonekitError>`       | Oldest-first tail.                                                      |
| `LocationStore::all(&self) -> Result<Vec<LocationRecord>, PhonekitError>`                         | Every row.                                                              |
| `LocationStore::unsynced(&self, limit: usize) -> Result<Vec<LocationRecord>, PhonekitError>`      | Outbox rows.                                                            |
| `LocationStore::mark_synced(&self, ids: &[String]) -> Result<(), PhonekitError>`                  | Clear outbox flags after a push.                                        |
| `LocationStore::import_jsonl(&self, path, source, device) -> Result<usize, PhonekitError>`        | Idempotent legacy JSONL import.                                         |
| `fn record_to_json(rec: &LocationRecord) -> String`                                               | Compact wire JSON (raw_json stays local).                               |
| `fn record_from_json(v: &serde_json::Value) -> Option<LocationRecord>`                            | Inverse (Mac receiver side).                                            |
| `fn mac_ingest_addr() -> Option<String>`                                                          | Mac address from `mac_host`; None unset.                                |
| `fn sync_location_outbox(store: &LocationStore) -> Result<usize, PhonekitError>`                  | Push unsynced rows to the Mac; rows stay queued on failure.             |
| `fn phone_location_store() -> Result<LocationStore, PhonekitError>`                               | The phone outbox (`~/phonekit.db`) with one-time legacy import.         |
| `fn record_location(fix: &LocationFix, source: LocationSource) -> usize`                          | Insert + best-effort push; the row is durable even when the push fails. |

### `ops`

| Item                                                           | Purpose                                                             |
| -------------------------------------------------------------- | ------------------------------------------------------------------- |
| `fn net_addrs() -> Vec<(String, String)>`                      | (interface, IPv4) pairs via `ifconfig` (netlink is SELinux-denied). |
| `fn storage_rows() -> Vec<(String, u64)>`                      | Per-directory KB under shared storage.                              |
| `fn make_qr_png(text: &str) -> Result<PathBuf, PhonekitError>` | QR PNG into `Download/`.                                            |
| `fn git_backup() -> Result<usize, PhonekitError>`              | Bundle every repo under `~/git`, rsync bundles to the Mac.          |
| `fn ship_logs() -> Result<usize, PhonekitError>`               | Rsync the log files to the Mac backup dir.                          |
| `fn bwtest() -> Result<String, PhonekitError>`                 | 5 MiB round-trip to the Mac; formatted log line.                    |

### `rsync`

| Item                                                                                       | Purpose                                                            |
| ------------------------------------------------------------------------------------------ | ------------------------------------------------------------------ |
| `struct RsyncPhotoSync`                                                                    | `PhotoSync` adapter with injected host/key/dest.                   |
| `RsyncPhotoSync::new(mac_host, mac_key, dest) -> Self`                                     | Constructor.                                                       |
| `RsyncPhotoSync::from_config() -> Self`                                                    | Build once from `~/.phonekit.toml`.                                |
| `fn rsync_to_mac(root: &Path, files: &[PathBuf], dest: &str) -> Result<(), PhonekitError>` | Rsync the files (relative to root) over tailnet SSH.               |
| `fn sync_all_now() -> Result<usize, PhonekitError>`                                        | Incremental DCIM push (hook `/sync`): files newer than the marker. |

### `status`

| Item                                             | Purpose                                        |
| ------------------------------------------------ | ---------------------------------------------- |
| `struct TermuxStatusSource`                      | `StatusSource` adapter: raw probes only.       |
| `TermuxStatusSource::new(home: PathBuf) -> Self` | Constructor.                                   |
| `fn gather_status() -> StatusReport`             | Probe + `assemble_status` convenience wrapper. |

### `termux`

| Item                                                                            | Purpose                                                                   |
| ------------------------------------------------------------------------------- | ------------------------------------------------------------------------- |
| `struct TermuxBatteryProbe`                                                     | `BatteryProbe` adapter over `termux-battery-status`.                      |
| `fn poll_termux_location(provider: &str) -> Result<LocationFix, PhonekitError>` | One Termux:API fix (60 s timeout), cached to `termux-location-last.json`. |
| `fn clipboard_get() -> Result<String, PhonekitError>`                           | Android clipboard, falling back to `~/clipboard.txt`.                     |
| `fn clipboard_set(text: &str) -> Result<(), PhonekitError>`                     | Write `~/clipboard.txt` + best-effort Android clipboard.                  |

### `tiles`

No public items: mbtiles pack lookup, disk cache, OSM fetch, and content-type sniffing are internal to the HTTP adapter.
