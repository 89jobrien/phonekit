# Design: Phone Dotfiles Bootstrap

Supersedes the `512cb8e` revision (phonekit-stack scope). This revision is the
output of the 2026-12-16 `godmode:brainstorm` re-run: **whole-home scope**,
snapshot-all capture with review gate, clone-from-remotes repo restore.

## Context Map

### Files to Modify

| File                                              | Purpose                 | Changes Needed                                                                                                                                                                                                                                                                                  |
| ------------------------------------------------- | ----------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `crates/phonekit-domain/src/services/dotfiles.rs` | New: pure planning      | `FileState`, `FileEntry`, `RepoSpec`, `BootstrapState`, `BootstrapStep`, `plan_bootstrap`, `format_bootstrap_step`, `summarize_drift`, `review_gate_lines` + tests                                                                                                                              |
| `crates/phonekit-domain/src/services/mod.rs`      | Re-exports              | `pub mod dotfiles;` + `pub use dotfiles::{...}`                                                                                                                                                                                                                                                 |
| `crates/phonekit-infra/src/dotfiles/mod.rs`       | New: adapter            | `Manifest`, `ManifestRepo`, `ManifestSecrets`, `PathRecord`, `PathsManifest`, `ExportReport`, `Dotfiles::{new, load_manifest, load_paths, observe, apply, restore_secrets, export, status_json, copy_file}`, `bootstrap`, `dotfiles_status`, `dotfiles_export`, `default_dotfiles_root` + tests |
| `crates/phonekit-infra/src/lib.rs`                | Re-exports              | `pub mod dotfiles;`, doc bullet, `pub use dotfiles::{...}`                                                                                                                                                                                                                                      |
| `crates/phonekit/src/main.rs`                     | CLI dispatch            | `bootstrap`, `dotfiles` arms + `run_bootstrap`, `run_dotfiles`, `dotfiles_root_arg`, USAGE                                                                                                                                                                                                      |
| `crates/phonekit/tests/cli_dotfiles.rs`           | New: binary-spawn tests | Dry-run plan, status drift, temp HOME                                                                                                                                                                                                                                                           |
| `crates/phonekit-mac/src/main.rs`                 | Companion               | `ssh_phone_config`, `ssh_phone`, `ssh_phone_output`, `provision_plan_lines`, `ensure_authorized_key_at`, `ensure_authorized_key`, `shred_dir`, `provision`, dispatch + usage, `doctor` dotfiles check + tests                                                                                   |
| `dotfiles-seed/`                                  | New: private-repo seed  | `bootstrap.sh`, `manifest.toml`, `packages.txt`, `home/.phonekit.toml` placeholder, `home/.ssh/authorized_keys` placeholder, service `run` files, `termux/boot/phonekit.sh`, `README.md`                                                                                                        |
| `README.md`                                       | Docs                    | Fresh-device restore paragraph; Mac `provision` command                                                                                                                                                                                                                                         |

### Dependencies (may need updates)

| File                                                                                             | Relationship                                                                                               |
| ------------------------------------------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------- |
| `crates/phonekit-infra/src/bringup.rs`                                                           | `apply` delegates final step to `bring_up()`; `WATCH_SERVICE`/`SERVE_SERVICE` read for down-file detection |
| `crates/phonekit-infra/src/lib.rs` `home()`                                                      | Observer root; `prefix_dir` mirrors `status::service_dir` derivation                                       |
| `crates/phonekit-infra/src/config_store/mod.rs`                                                  | Atomic temp+rename pattern reused; copy-not-symlink constraint (`~/.phonekit.toml` rename-over)            |
| `crates/phonekit-mac/src/main.rs` `run_output`, `check`, `phone_peer_online`, `deploy`, `doctor` | Reused by `provision`; `doctor` gains one check                                                            |
| `Cargo.toml` (workspace)                                                                         | No new crates: infra already has serde/toml/serde_json/sha2; domain stays zero-dep                         |

### Test Coverage

| Test                                                   | Covers                                                                                                      |
| ------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------- |
| `bringup.rs` inline (7 tests)                          | Planner-test pattern (cold/warm/partial)                                                                    |
| `config_store/mod.rs` inline (tempdir store)           | Round-trip pattern for infra tests                                                                          |
| `crates/phonekit/tests/integration_serve.rs` (ignored) | `env!("CARGO_BIN_EXE_phonekit")` spawn pattern                                                              |
| `crates/phonekit-mac/src/main.rs` inline (`tmp_root`)  | Tempdir pattern for Mac tests                                                                               |
| _Gap (accepted)_                                       | `pkg`/`git clone`/`age`/live-Termux paths: `#[ignore]` live tests; proof is the operator provision sequence |

### Reference Patterns

| File                                            | Pattern to Follow                                                      |
| ----------------------------------------------- | ---------------------------------------------------------------------- |
| `crates/phonekit-infra/src/bringup.rs`          | Pure `plan_up(state)` + thin executor                                  |
| `crates/phonekit-domain/src/services/status.rs` | Snapshot struct in, derived report out                                 |
| `crates/phonekit-infra/src/config_store/mod.rs` | Constructor injection, temp+rename, `PhonekitError::Io`                |
| `crates/phonekit-mac/src/main.rs`               | `fn name() -> bool` commands, `run_output`/`check`, dispatch in `main` |

### Risk

- [ ] Public API change: additive only
- [ ] Serialization change: none to existing files; `manifest.toml`/`paths.toml` are new formats
- [ ] CLI `--json` consumers: new `dotfiles status --json` only
- [ ] Cross-crate: domain → infra → phone/mac binaries, sequenced tasks
- [ ] `age` Termux package unverified until on-device check; fallback `openssl enc -aes-256-cbc -pbkdf2`

## Goal

Restore a fresh or wiped Termux to the user's whole home directory (with selective Rust state) plus the full phonekit stack, from a private dotfiles repo driven from the Mac, with only Android-app installs left manual.

## Approved Approach

**A. Snapshot-and-converge**: export snapshots the $HOME tree (minus denylist) into the private repo with a generated path/mode/sha256 manifest and a review gate over newly-seen paths; the phone converges per-file (copy with modes, never symlink) via a pure planner; `phonekit-mac provision` pushes tree + decrypted secrets and runs the converge remotely. Selected over symlink-farm (exception-list fragility) and Mac-generated-bundle (weak on-phone fallback).

Brainstorm decisions (2026-12-16, godmode:brainstorm): (1) source of truth = separate private dotfiles repo; (2) secrets = age-encrypted dual-recipient bundle escrowed on the Mac; (3) scope = whole home directory including Rust; (4) driver = both, Mac primary; (5) Rust = reinstall toolchain, restore `.cargo/config.toml` from snapshot and `credentials.toml` from secrets, registry cache re-downloads; (6) capture = snapshot-all + review gate; (7) repos = clone from remotes list after secrets restore.

## Crate Ownership

- **Owner crate**: `phonekit-domain` — pure planning (`plan_bootstrap`) over an observed snapshot; zero external dependencies preserved
- **Affected crates**: `phonekit-infra` (adapter: manifest/observe/apply/export), `phonekit` (thin CLI dispatch), `phonekit-mac` (provision driving adapter + doctor check)
- Four crates are touched because the two binaries are thin drivers; all logic lives in domain + infra, matching the `bring_up` precedent. No new crate.

## Public API

### Traits

None new. Following the `bringup::plan_up` and `StatusSnapshot` precedents, planning is a pure function over an observed snapshot value, and the executing adapter is concrete (single implementation, Termux-only). A port trait would be speculative abstraction with exactly one impl.

### Types

```rust
// crates/phonekit-domain/src/services/dotfiles.rs

/// Per-file convergence state, computed by the infra observer (hash + mode).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileState {
    Identical,
    Missing,
    Different,
    WrongMode,
}

/// One snapshot file: appearance in the dotfiles root vs its live target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub source: PathBuf,
    pub target: PathBuf,
    pub mode: u32,
    pub state: FileState,
}

/// One git repo to restore by cloning (after secrets, so SSH auth works).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoSpec {
    pub name: String,
    pub url: String,
    pub path: PathBuf,
    pub branch: String,
}

/// Observed phone state the planner consumes. Probing lives in infra.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootstrapState {
    pub missing_packages: Vec<String>,
    pub storage_linked: bool,
    pub files: Vec<FileEntry>,
    pub missing_repos: Vec<RepoSpec>,
    pub down_files: Vec<String>,
    pub secrets_pending: bool,
    pub checklist: Vec<String>,
}

/// One convergence step, in planner-emitted order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootstrapStep {
    InstallPackages(Vec<String>),
    SetupStorage,
    CopyFile { source: PathBuf, target: PathBuf, mode: u32 },
    RestoreSecrets,
    CloneRepo(RepoSpec),
    RemoveDownFile(String),
    BringUp,
    PrintChecklist(Vec<String>),
}
```

```rust
// crates/phonekit-infra/src/dotfiles/mod.rs

/// One `[[repos]]` manifest entry (`path` is relative to $HOME).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ManifestRepo {
    pub name: String,
    pub url: String,
    pub path: String,
    #[serde(default = "default_main_branch")]
    pub branch: String,
}

/// `[secrets]` manifest section (paths relative to the dotfiles root).
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct ManifestSecrets {
    #[serde(default)]
    pub bundle: String,
    #[serde(default)]
    pub pubkey: String,
}

/// `manifest.toml`: hand-maintained policy (snapshot contents are generated).
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct Manifest {
    #[serde(default)]
    pub deny: Vec<String>,
    #[serde(default)]
    pub repos: Vec<ManifestRepo>,
    #[serde(default)]
    pub checklist: Vec<String>,
    #[serde(default)]
    pub secrets: Option<ManifestSecrets>,
}

/// One generated `paths.toml` record (values; keys are snapshot-relative paths).
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct PathRecord {
    pub mode: u32,
    pub sha256: String,
    pub size: u64,
}

/// Generated at export: snapshot-relative path (`home/…`, `prefix/…`) → record.
pub type PathsManifest = std::collections::BTreeMap<String, PathRecord>;

/// Infra adapter: constructor-injected roots, owns all fs/process effects.
pub struct Dotfiles {
    root: PathBuf,
    home: PathBuf,
    prefix: PathBuf,
}

/// Result of `export`: written paths plus review-gate lines for human commit review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportReport {
    pub written: Vec<String>,
    pub review_lines: Vec<String>,
}
```

Private-repo layout (canonical; `dotfiles-seed/` in this repo seeds it):

```text
manifest.toml              deny globs, [[repos]], checklist, [secrets]
paths.toml                 GENERATED: snapshot path -> {mode, sha256, size}
packages.txt               apt-mark showmanual snapshot
snapshot/home/...          mirrored $HOME minus denylist (storage/ not followed)
snapshot/prefix/var/service/phonekit-{watch,serve}/run
secrets.age                dual-recipient age (phone pubkey + Mac escrow pubkey):
                           .ssh/id_ed25519{,.pub}, .ssh/phonekit-age.key,
                           etc/ssh/ssh_host_*_key{,.pub}, .cargo/credentials.toml
pubkeys/phone-age.pub      pubkeys/mac-age.pub
bootstrap.sh               on-phone fallback entry point
README.md                  phase-0 manual checklist (Android apps, Samsung battery, sshd)
```

Default denylist (manifest `deny`, overridable): `target/`, `.cargo/registry/`, `.cargo/git/`, `.rustup/`, `.cargo/credentials.toml` (secrets only, never snapshot), `thumb-cache/`, `tile-cache/`, `.cache/`, `*.log`, `*.db`, `*.db-wal`, `*.db-shm`, `storage/`.

### Functions

```rust
// crates/phonekit-domain/src/services/dotfiles.rs
pub fn plan_bootstrap(state: &BootstrapState) -> Vec<BootstrapStep>;
pub fn format_bootstrap_step(step: &BootstrapStep) -> String;
pub fn summarize_drift(state: &BootstrapState) -> Vec<String>;
pub fn review_gate_lines(
    previous: &std::collections::BTreeMap<String, u64>,
    current: &std::collections::BTreeMap<String, u64>,
) -> Vec<String>; // "NEW <path> (<size> bytes)" / "GONE <path>", sorted

// crates/phonekit-infra/src/dotfiles/mod.rs
impl Dotfiles {
    pub fn new(root: PathBuf, home: PathBuf, prefix: PathBuf) -> Self;
    pub fn load_manifest(&self) -> Result<Manifest, PhonekitError>;
    pub fn load_paths(&self) -> Result<PathsManifest, PhonekitError>; // missing file = empty map
    pub fn observe(&self, manifest: &Manifest, paths: &PathsManifest)
        -> Result<BootstrapState, PhonekitError>;
    pub fn apply(&self, manifest: &Manifest, steps: &[BootstrapStep])
        -> Result<(), PhonekitError>;
    pub fn restore_secrets(&self, manifest: &Manifest) -> Result<(), PhonekitError>;
    pub fn export(&self, manifest: &Manifest) -> Result<ExportReport, PhonekitError>;
    pub fn status_json(&self, state: &BootstrapState) -> String;
    pub fn copy_file(source: &Path, target: &Path, mode: u32)
        -> Result<(), PhonekitError>;
}

pub const DEFAULT_DOTFILES_DIRNAME: &str = "phone-dotfiles";
pub fn default_dotfiles_root() -> PathBuf;
pub fn bootstrap(root: PathBuf, dry_run: bool) -> Result<(), PhonekitError>;
pub fn dotfiles_status(root: PathBuf, json: bool) -> Result<String, PhonekitError>;
pub fn dotfiles_export(root: PathBuf) -> Result<ExportReport, PhonekitError>;
```

```rust
// crates/phonekit-mac/src/main.rs (private helpers, existing file style)
fn ssh_phone_config() -> PathBuf;
fn ssh_phone_output(remote: &str) -> String;
fn ssh_phone(remote: &str) -> bool;
fn provision_plan_lines(dotfiles: &Path, has_secrets: bool) -> Vec<String>;
fn find_ndk_clang_in(roots: &[PathBuf]) -> Option<PathBuf>;
fn android_ndk_clang() -> Option<PathBuf>;
fn ensure_authorized_key_at(path: &Path, pubkey_line: &str) -> bool;
fn ensure_authorized_key(pubkey_line: &str) -> bool;
fn shred_dir(dir: &Path);
fn provision(dotfiles_arg: Option<&str>, dry_run: bool) -> bool;
```

New CLI surface: `phonekit bootstrap [--dry-run] [--from DIR]`;
`phonekit dotfiles <status [--json] | export> [--from DIR]`;
`phonekit-mac provision [--dry-run] [--dotfiles DIR]` (default `~/dev/phone-dotfiles`).
`phonekit-mac doctor` gains one `phone dotfiles` check line.

## Data Flow

1. **Converge**: manifest + paths + live probes → `observe` → `plan_bootstrap` → infra executor performs each step (`pkg install -y`, `termux-setup-storage`, atomic copies with `.dotfiles-bak`, `age` decrypt restore, `git clone`, `down` removal, `bring_up()`).
2. **Capture**: live $HOME walk (denylist applied, `storage/` not followed, credentials excluded to secrets) → snapshot tree + regenerated `paths.toml` + `packages.txt` → review-gate lines vs previous `paths.toml` → human reviews and commits from the Mac.
3. **Provision**: Mac cross-compiles phonekit (`--target aarch64-linux-android`, NDK clang linker — on-phone cargo build is broken with Termux rustc 1.100.1, see AGENTS.md) → rsyncs checkout + binary artefact (`phonekit-bin`, untracked) → decrypts `secrets.age` locally (escrow key `$PHONEKIT_AGE_KEY` or `~/.config/phonekit/age.key`) → stages 0700 tempdir → pushes ssh/cargo/host keys over SSH, ensures phone pubkey in Mac `authorized_keys`, shreds stage → remote `bootstrap.sh` (packages incl. rust; installs the `phonekit-bin` artefact to `$PREFIX/bin`) → remote `phonekit bootstrap` → `doctor` verifies including dotfiles drift.

## Hexagonal Boundaries

- **Port** (trait): none new — planner consumes the `BootstrapState` snapshot value (the `plan_up`/`StatusSnapshot` precedent); composition-root binaries are the driving adapters
- **Adapter** (impl): `Dotfiles` in `phonekit_infra::dotfiles` owns filesystem/process effects (`pkg`, `termux-setup-storage`, `age`+`tar`, `git clone`, atomic copies); `provision` in `phonekit-mac` composes ssh/rsync/age as a driving adapter
- **Services**: `plan_bootstrap`, `format_bootstrap_step`, `summarize_drift`, `review_gate_lines` in `phonekit_domain::services::dotfiles`

## Out of Scope

- Android-app installs/config (Termux:API/Boot/APK set, Tailscale, Syncthing, OwnTracks, GPS Logger) — printed/probed checklist only
- Symlink-based apply; config templating (private repo carries real values)
- Deleting live-only or GONE files at apply time (report-only; convergence is additive)
- Fixing `deploy()` (debug build, on-phone cargo — broken with Termux rustc 1.100.1 per AGENTS.md; `provision` cross-compiles on the Mac instead) or `status`'s hard-coded `syncthing` runit probe
- Cross-architecture/device restore guarantees (target: this Galaxy S25 class; toolchain dirs excluded by design)
- New Cargo dependencies (`age`/`tar`/`git`/`pkg` are runtime binaries)

## Risk

- [ ] Breaking API changes: **no** — additive types/functions/subcommands only; `doctor` gains one line
- [ ] New external dependency: **no** Cargo deps; runtime `age` binary (Termux + Mac) with documented `openssl` fallback if the Termux package is unavailable
- [ ] Feature flag required: **no**
- [ ] Behaviour risk concentrates in snapshot-apply over a whole home directory: mitigated by `--dry-run` everywhere, rolling `.dotfiles-bak`, denylist + review gate at capture, tempdir round-trip tests, Mac `doctor` verification, and convergent-only apply (never deletes)
- [ ] Snapshot-all can capture junk unexpectedly (unknown bulk dirs): review-gate lines print sizes for `NEW` paths; operator runs a `git ls-files` key-pattern check before first commit
