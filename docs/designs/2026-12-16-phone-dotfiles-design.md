# Design: Phone Dotfiles Bootstrap

Decisions (2026-12-16): canonical config in a **separate private dotfiles repo**;
secrets **age-encrypted, escrowed on the Mac, restored on bootstrap**; scope is
**phonekit stack + Termux base**; provisioning is **Mac-driven primary** with an
on-phone fallback.

## Context Map

### Files to Modify

| File                                              | Purpose                                    | Changes Needed                                                                                                             |
| ------------------------------------------------- | ------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------- |
| `crates/phonekit-domain/src/services/dotfiles.rs` | New: pure bootstrap planning               | `BootstrapState`, `BootstrapStep`, `plan_bootstrap`, `format_bootstrap_step`, `summarize_drift`, `FileEntry`/`FileState`   |
| `crates/phonekit-domain/src/services/mod.rs`      | Service re-exports                         | `pub mod dotfiles; pub use dotfiles::{...}`                                                                                |
| `crates/phonekit-infra/src/dotfiles/mod.rs`       | New: manifest/observe/apply/export adapter | `Dotfiles` struct, manifest TOML load, hashing, atomic copy, `pkg`/`termux-setup-storage`/`age` shell-outs, status JSON    |
| `crates/phonekit-infra/src/lib.rs`                | Re-exports                                 | `pub mod dotfiles`, `bootstrap`, `dotfiles_status`, `dotfiles_export`                                                      |
| `crates/phonekit/src/main.rs`                     | CLI dispatch                               | `bootstrap` and `dotfiles <status\|export>` arms, USAGE line                                                               |
| `crates/phonekit-mac/src/main.rs`                 | Companion                                  | `provision()` + `provision_plan_lines()` + `ssh_phone` helpers, dispatch, `doctor` dotfiles check                          |
| `dotfiles-seed/`                                  | New: seed for the private repo             | `bootstrap.sh`, `manifest.toml`, `README.md`, service `run` files, `termux/boot/phonekit.sh`, `.phonekit.toml` placeholder |
| `README.md`                                       | Docs                                       | Phone quickstart + Mac `provision` command                                                                                 |

### Dependencies (may need updates)

| File                                            | Relationship                                                                                                             |
| ----------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------ |
| `crates/phonekit-infra/src/bringup.rs`          | `bootstrap` delegates its final step to `bring_up()`; `WATCH_SERVICE`/`SERVE_SERVICE`/`service_dir()` reused             |
| `crates/phonekit-infra/src/config_store/mod.rs` | Atomic temp+rename copy pattern reused; `~/.phonekit.toml` must be a copy, never a symlink (rename-over would detach it) |
| `crates/phonekit-infra/src/status/mod.rs`       | `service_dir()` prefix derivation (`home().parent()/usr`) mirrored by dotfiles observe                                   |
| `crates/phonekit-mac/src/main.rs` `deploy()`    | Shares ssh/rsync shape; provision release-builds where deploy debug-builds (flagged inconsistency, not fixed here)       |
| `Cargo.toml` (workspace)                        | No new crates: infra already has serde/toml/serde_json/sha2; domain stays zero-dep                                       |

### Test Coverage

| Test                                         | Covers                                                                                                              |
| -------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| `bringup.rs` inline tests (7)                | Reference pattern for planner tests (cold/warm/partial states)                                                      |
| `config_store/mod.rs` inline tests           | Tempdir store round-trip pattern for infra export/apply tests                                                       |
| `crates/phonekit/tests/integration_serve.rs` | Binary-spawn pattern for CLI dispatch tests                                                                         |
| _Gap_                                        | No existing dotfiles/manifest/provision coverage — all new; `pkg`/`age`/live-phone paths are `#[ignore]` live tests |

### Reference Patterns

| File                                                    | Pattern to Follow                                                        |
| ------------------------------------------------------- | ------------------------------------------------------------------------ |
| `crates/phonekit-infra/src/bringup.rs`                  | Pure `plan_up(state) -> Vec<UpStep>` + thin executor; unit-tested states |
| `crates/phonekit-infra/src/config_store/mod.rs`         | Constructor-injected paths, atomic write, tempdir tests                  |
| `crates/phonekit/src/main.rs`                           | `run_*` dispatch functions, `--flag` scanning                            |
| `crates/phonekit-mac/src/main.rs` `deploy()`/`doctor()` | ssh/rsync via `ssh-phone-config`, `check()` reporting lines              |

### Risk

- [ ] No public API removal: all additions are new items; `RsyncPhotoSync` etc untouched
- [ ] No serialization format change to existing persisted files; new `manifest.toml` format is additive
- [ ] CLI output: new subcommands only; existing output unchanged (`doctor` gains one line)
- [ ] Cross-crate: domain (plan) → infra (execute) → phone binary (dispatch) → mac (provision); ordering matters, tasks are sequenced
- [ ] `age` availability in Termux (`pkg install age`) unverified — implementation task checks `pkg show age` on-device; fallback is `openssl enc -aes-256-cbc -pbkdf2`
- [ ] Live phone state is mid-rebuild (2026-12-16 inventory): phonekit binary absent from `$PREFIX/bin`, services `down`, no `~/.ssh/id_ed25519`, no `mac_host` in `~/.phonekit.toml` — first export captures whatever exists; provision is the recovery path

## Goal

A fresh Termux install (or a wiped one) can be restored to the full phonekit
stack — packages, binary, services, config, keys, boot persistence — from a
private dotfiles repo, driven from the Mac, with only Android-app installs left
as a manual checklist.

## Approved Approach

Three actors:

1. **Private repo** `89jobrien/phone-dotfiles` holds canonical state (real
   values, ciphertext secrets). Layout mirrors targets:
   `manifest.toml` (packages file, file list with root+mode, checklist,
   secrets bundle/pubkey paths), `packages.txt` (`apt-mark showmanual`
   snapshot), `home/…`, `prefix/…` (service units), `termux/…` (boot),
   `secrets.age`, `pubkeys/phone-age.pub`, `bootstrap.sh`, `README.md`.
   Apply **copies** files (atomic temp+rename, rolling `.dotfiles-bak` backup
   when overwriting differing content); never symlinks.
2. **Phone**: `phonekit bootstrap [--dry-run] [--from DIR]`,
   `phonekit dotfiles status [--json]`, `phonekit dotfiles export [--to DIR]`
   backed by the domain planner + infra adapter. Export refreshes file
   contents, `packages.txt`, and re-encrypts `secrets.age` to the phone age
   pubkey; it writes files only — committing is the Mac's job.
3. **Mac**: `phonekit-mac provision [--dry-run] [--dotfiles DIR]` (default
   `~/dev/phone-dotfiles`): preflight → rsync dotfiles to `phone:~/phone-dotfiles/`
   → decrypt `secrets.age` on the Mac (age private key escrowed at
   `~/.config/phonekit/age.key`, mode 0600, or `$PHONEKIT_AGE_KEY`), stage in a
   0700 tempdir, push key material over SSH with correct modes, ensure the
   phone pubkey is in Mac `~/.ssh/authorized_keys`, shred staging → remote
   `bootstrap.sh` (packages, clone phonekit if absent, release build+install)
   → remote `phonekit bootstrap` → `doctor` verify (gains a dotfiles-drift
   check via remote `dotfiles status --json`).

Secrets source of truth is the Mac escrow; phone copies are derived. Phone-side
export encrypts to the phone age **pubkey** (public, committed in the private
repo); the matching private key lives at `~/.ssh/phonekit-age.key` on the phone
and is itself inside the bundle for restore. On-phone fallback restore needs
the age key present; without it, `RestoreSecrets` errors with guidance to run
Mac `provision`.

Phase 0 (manual, documented in the private repo README, printed by both entry
points): matched F-Droid Termux + Termux:API + Termux:Boot, Tailscale login,
`pkg install openssh`, paste Mac pubkey into `~/.ssh/authorized_keys`, start
`sshd`. Checklist-only items Termux cannot automate: Syncthing-android pairing,
OwnTracks endpoint, GPS Logger folder pairing, Samsung battery-unrestricted
for Termux/Tailscale/Syncthing. Presence is probed via `pm list packages`
where possible.

## Crate Ownership

- **Owner crate**: `phonekit-domain` (planner) + `phonekit-infra` (adapter)
- **Affected crates**: `phonekit` (dispatch), `phonekit-mac` (provision/doctor)
- **New external dependency**: none in Cargo; runtime binaries `pkg`, `age`, `tar` on-device, `age` on the Mac

## Public API

### Domain (`phonekit_domain::services::dotfiles`, zero external deps)

```rust
pub enum FileState { Identical, Missing, Different, WrongMode }

pub struct FileEntry {
    pub source: PathBuf,   // in dotfiles root
    pub target: PathBuf,   // resolved absolute target
    pub mode: u32,
    pub state: FileState,
}

pub struct BootstrapState {
    pub missing_packages: Vec<String>,
    pub storage_linked: bool,
    pub files: Vec<FileEntry>,
    pub down_files: Vec<String>,     // service units carrying a `down` file
    pub secrets_pending: bool,       // bundle present, key material missing
    pub probe_addr: String,          // carried for the BringUp step's verify
    pub checklist: Vec<String>,
}

pub enum BootstrapStep {
    InstallPackages(Vec<String>),
    SetupStorage,
    CopyFile { source: PathBuf, target: PathBuf, mode: u32 },
    RestoreSecrets,
    RemoveDownFile(String),
    BringUp,
    PrintChecklist(Vec<String>),
}

pub fn plan_bootstrap(state: &BootstrapState) -> Vec<BootstrapStep>;
pub fn format_bootstrap_step(step: &BootstrapStep) -> String;
pub fn summarize_drift(state: &BootstrapState) -> Vec<String>;
```

Step order: packages → storage → copies (manifest order) → secrets → down-file
removal → bring-up → checklist. `BringUp` delegates to `bring_up()` (which
verifies `/healthz`), so no separate verify step. `summarize_drift` emits
`OK|MISSING|DIFF|MODE <path>`, `PKG-MISSING <name>`, `DOWN <unit>` lines.

### Infra (`phonekit_infra::dotfiles`)

```rust
pub struct Dotfiles { root: PathBuf, home: PathBuf, prefix: PathBuf }
impl Dotfiles {
    pub fn new(root: PathBuf, home: PathBuf, prefix: PathBuf) -> Self;
    pub fn load_manifest(&self) -> Result<Manifest, PhonekitError>;
    pub fn observe(&self, manifest: &Manifest) -> Result<BootstrapState, PhonekitError>;
    pub fn apply(&self, steps: &[BootstrapStep]) -> Result<(), PhonekitError>;
    pub fn export(&self, manifest: &Manifest) -> Result<Vec<String>, PhonekitError>;
    pub fn status_json(&self, state: &BootstrapState) -> String;
}

pub const DEFAULT_DOTFILES_DIRNAME: &str = "phone-dotfiles";
pub fn bootstrap(root: PathBuf, dry_run: bool) -> Result<(), PhonekitError>;
pub fn dotfiles_status(root: PathBuf, json: bool) -> Result<String, PhonekitError>;
pub fn dotfiles_export(root: PathBuf) -> Result<Vec<String>, PhonekitError>;
```

Manifest TOML: `packages_file` (default `packages.txt`), `files[]`
(`source`, `root` ∈ `home|prefix|termux`, `rel`, `mode`), `checklist[]`,
`secrets { bundle, pubkey }`. Observe hashes source/target with sha2 (infra
dep), compares unix modes; missing source in manifest is an `Err` naming the
path. Prefix derivation mirrors `status::service_dir` (`home().parent()/usr`,
fallback `/data/data/com.termux/files/usr`). Secrets bundle = tar of
`~/.ssh/id_ed25519{,.pub}`, `~/.ssh/phonekit-age.key`, `$PREFIX/etc/ssh/ssh_host_*_key{,.pub}`,
age-encrypted via the `age` binary; absent `age` on export degrades to a
reported note, on restore to a hard error with guidance.

### Mac (`phonekit-mac provision`)

```rust
fn provision_plan_lines(dotfiles: &Path, has_secrets: bool) -> Vec<String>; // pure, unit-tested
fn provision(dotfiles_arg: Option<&str>, dry_run: bool) -> bool;
fn ssh_phone(remote: &str) -> bool;
fn ssh_phone_output(remote: &str) -> String;
fn ensure_authorized_key(pubkey_line: &str) -> bool; // append-if-missing, tempdir-tested core split out
```

## Data Flow

1. **Bootstrap**: manifest + live probes → `observe` → `plan_bootstrap` → executor prints `format_bootstrap_step` per step then performs it (`pkg install -y`, `termux-setup-storage`, atomic copies, age decrypt, `down` removal, `bring_up()`).
2. **Export**: live files → dotfiles root (contents), `apt-mark showmanual` → `packages.txt`, key material → tar → `age -r <pubkey>` → `secrets.age`. Returns written paths; Mac commits.
3. **Provision**: Mac rsyncs checkout → phone; decrypts bundle locally; rsyncs staged keys; ensures Mac `authorized_keys`; remote `bootstrap.sh` + `phonekit bootstrap`; `doctor` verifies incl. dotfiles drift.

## Hexagonal Boundaries

- **Ports**: none new — planning is pure over an observed snapshot (the `plan_up`/`StatusSnapshot` precedent); hashing/file probing is adapter work
- **Adapters**: `Dotfiles` (infra) owns all fs/process effects; Mac `provision` is a driving adapter composing ssh/rsync/age
- **Services**: `plan_bootstrap`, `summarize_drift`, `format_bootstrap_step` (domain)

## Out of Scope

- Android-app provisioning (APK installs, Syncthing/OwnTracks/GPS-Logger/Tailscale configuration) — checklist + `pm list packages` probe only
- Whole-home dotfiles (`~/git` clones, shell/editor configs beyond phonekit's own) — manifest is extensible (`root`/`rel` entries), v1 seeds phonekit scope only
- Fixing `deploy()`'s debug build, `status`'s hard-coded `syncthing` service probe (Syncthing is an Android app, not a runit unit)
- Symlink-based apply, config templating/placeholders (private repo carries real values)

## Alternatives Considered (rejected)

- **Templates in the public phonekit repo** — rejected by user decision: private repo carries real values, no placeholder machinery
- **Fresh-generated keys every bootstrap** — rejected by user decision: encrypted escrow preserves host/client identity (`known_hosts`, Mac `authorized_keys`)
- **Phone-only bootstrap (no Mac driver)** — rejected by user decision: Mac-driven primary (secrets escrow + pubkey install live there), on-phone `bootstrap.sh` is fallback
- **Syncthing shared-storage canonical store** — rejected: sync conflicts on live config, wrong place for `$PREFIX` service units and keys
- **New `phonekit-bootstrap` binary/crate** — rejected: the planner/executor split mirrors `bring_up` inside existing crates; a new binary duplicates composition-root wiring

## Risk

- [ ] Breaking API changes: **no** — additive only
- [ ] New external dependency: **no** Cargo deps; runtime `age` binary (Termux + Mac) with documented fallback
- [ ] Behaviour risk concentrates in `apply` (file copies into `$PREFIX`, key restore): mitigated by `--dry-run` everywhere, rolling `.dotfiles-bak`, tempdir round-trip tests, and Mac `doctor` verification
- [ ] First real run is against the live phone mid-rebuild — provision's preflight + dry-run are mandatory first steps, recorded as an explicit operator task in the plan
