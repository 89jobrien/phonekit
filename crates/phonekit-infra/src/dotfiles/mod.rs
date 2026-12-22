//! Dotfiles adapter: manifest/paths load, live-state observation, and
//! (Tasks 3-4) apply/export execution. Planning is pure in
//! `phonekit_domain::services::dotfiles`; this module owns every
//! filesystem/process effect (mirrors `bringup`).
//!
//! Apply copies, never symlinks: `config_store::save` renames over
//! `~/.phonekit.toml`, which would silently detach a symlink.

use crate::*;
use phonekit_domain::PhonekitError;
use phonekit_domain::services::dotfiles::{
    BootstrapState, BootstrapStep, FileEntry, FileState, RepoSpec, format_bootstrap_step,
    plan_bootstrap, review_gate_lines, summarize_drift,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const DEFAULT_DOTFILES_DIRNAME: &str = "phone-dotfiles";
const PACKAGES_FILE: &str = "packages.txt";
const PATHS_FILE: &str = "paths.toml";
const SNAPSHOT_DIR: &str = "snapshot";
/// Phone age key, also carried inside `secrets.age` for phone-side restore.
const AGE_KEY_REL: &str = ".ssh/phonekit-age.key";

/// Key material carried in `secrets.age`, as staging-relative paths
/// (`stage/home/…`, `stage/prefix/…` inside the tar).
const SECRET_HOME_FILES: &[&str] = &[
    ".ssh/id_ed25519",
    ".ssh/id_ed25519.pub",
    ".ssh/phonekit-age.key",
    ".cargo/credentials.toml",
];
const SECRET_PREFIX_FILES: &[&str] = &[
    "etc/ssh/ssh_host_ed25519_key",
    "etc/ssh/ssh_host_ed25519_key.pub",
    "etc/ssh/ssh_host_rsa_key",
    "etc/ssh/ssh_host_rsa_key.pub",
    "etc/ssh/ssh_host_ecdsa_key",
    "etc/ssh/ssh_host_ecdsa_key.pub",
];

fn default_main_branch() -> String {
    "main".to_string()
}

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

/// `manifest.toml`: hand-maintained policy (snapshot contents generated).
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

/// One generated `paths.toml` record.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct PathRecord {
    pub mode: u32,
    pub sha256: String,
    pub size: u64,
}

/// Generated at export: snapshot-relative path (`home/…`, `prefix/…`) → record.
pub type PathsManifest = BTreeMap<String, PathRecord>;

pub fn default_dotfiles_root() -> PathBuf {
    home().join(DEFAULT_DOTFILES_DIRNAME)
}

/// Denylist match: `dir/` = path-prefix, `*.ext` = suffix, else exact.
/// Paths are `$HOME`-relative with `/` separators.
pub fn denied(rel: &str, deny: &[String]) -> bool {
    deny.iter().any(|d| {
        if let Some(prefix) = d.strip_suffix('/') {
            rel == prefix || rel.starts_with(&format!("{prefix}/"))
        } else if let Some(ext) = d.strip_prefix('*') {
            rel.ends_with(ext)
        } else {
            rel == d
        }
    })
}

pub struct Dotfiles {
    root: PathBuf,
    home: PathBuf,
    prefix: PathBuf,
}

impl Dotfiles {
    /// Constructor injection (config_store pattern).
    pub fn new(root: PathBuf, home: PathBuf, prefix: PathBuf) -> Self {
        Dotfiles { root, home, prefix }
    }

    pub fn load_manifest(&self) -> Result<Manifest, PhonekitError> {
        let path = self.root.join("manifest.toml");
        let text = std::fs::read_to_string(&path)
            .map_err(|e| PhonekitError::Io(format!("read {}: {e}", path.display())))?;
        toml::from_str(&text)
            .map_err(|e| PhonekitError::Io(format!("parse {}: {e}", path.display())))
    }

    /// Generated paths manifest; a missing file is an empty map (seed
    /// checkouts pre-first-export converge no files, by design).
    pub fn load_paths(&self) -> Result<PathsManifest, PhonekitError> {
        let path = self.root.join(PATHS_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text)
                .map_err(|e| PhonekitError::Io(format!("parse {}: {e}", path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(PathsManifest::new()),
            Err(e) => Err(PhonekitError::Io(format!("read {}: {e}", path.display()))),
        }
    }

    fn resolve_key(&self, key: &str) -> Result<PathBuf, PhonekitError> {
        if let Some(rest) = key.strip_prefix("home/") {
            Ok(self.home.join(rest))
        } else if let Some(rest) = key.strip_prefix("prefix/") {
            Ok(self.prefix.join(rest))
        } else {
            Err(PhonekitError::Io(format!(
                "paths.toml: unknown snapshot root in {key:?}"
            )))
        }
    }

    /// Snapshot the live phone against manifest + paths: per-file
    /// hash/mode state, missing packages/repos, `down` files, secrets.
    pub fn observe(
        &self,
        manifest: &Manifest,
        paths: &PathsManifest,
    ) -> Result<BootstrapState, PhonekitError> {
        let mut files = Vec::new();
        for (key, rec) in paths {
            let source = self.root.join(SNAPSHOT_DIR).join(key);
            if !source.is_file() {
                return Err(PhonekitError::Io(format!(
                    "snapshot source missing: {}",
                    source.display()
                )));
            }
            let target = self.resolve_key(key)?;
            files.push(FileEntry {
                state: observe_file(&source, &target, rec.mode),
                source,
                target,
                mode: rec.mode,
            });
        }
        let desired = self.desired_packages();
        let installed = installed_packages();
        let missing_packages: Vec<String> = desired
            .into_iter()
            .filter(|p| !installed.contains(p))
            .collect();
        let missing_repos: Vec<RepoSpec> = manifest
            .repos
            .iter()
            .filter(|r| !self.home.join(&r.path).join(".git").is_dir())
            .map(|r| RepoSpec {
                name: r.name.clone(),
                url: r.url.clone(),
                path: PathBuf::from(&r.path),
                branch: r.branch.clone(),
            })
            .collect();
        let mut down_files = Vec::new();
        for unit in [crate::bringup::WATCH_SERVICE, crate::bringup::SERVE_SERVICE] {
            let down = self.prefix.join("var/service").join(unit).join("down");
            if down.exists() {
                down_files.push(unit.to_string());
            }
        }
        let secrets_pending = manifest
            .secrets
            .as_ref()
            .map(|s| {
                self.root.join(&s.bundle).is_file() && !self.home.join(".ssh/id_ed25519").is_file()
            })
            .unwrap_or(false);
        Ok(BootstrapState {
            missing_packages,
            storage_linked: self.home.join("storage/shared").is_dir(),
            files,
            missing_repos,
            down_files,
            secrets_pending,
            checklist: manifest.checklist.clone(),
        })
    }

    fn desired_packages(&self) -> Vec<String> {
        let path = self.root.join(PACKAGES_FILE);
        std::fs::read_to_string(path)
            .map(|t| {
                t.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty() && !l.starts_with('#'))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Atomic copy (config_store temp+rename), mode applied; a differing
    /// pre-existing target is first saved to `<target>.dotfiles-bak`.
    pub fn copy_file(source: &Path, target: &Path, mode: u32) -> Result<(), PhonekitError> {
        let bytes = std::fs::read(source)
            .map_err(|e| PhonekitError::Io(format!("read {}: {e}", source.display())))?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| PhonekitError::Io(format!("mkdir {}: {e}", parent.display())))?;
        }
        if target.is_file() && file_hash(target).as_deref() != Some(&sha256_hex(&bytes)) {
            let bak = target.with_extension("dotfiles-bak");
            let _ = std::fs::copy(target, &bak);
        }
        let tmp = target.with_extension("dotfiles-tmp");
        std::fs::write(&tmp, &bytes)
            .map_err(|e| PhonekitError::Io(format!("write {}: {e}", tmp.display())))?;
        set_mode(&tmp, mode);
        std::fs::rename(&tmp, target)
            .map_err(|e| PhonekitError::Io(format!("rename {}: {e}", target.display())))
    }
}

impl Dotfiles {
    /// Execute a plan, printing each step first (dry-run parity).
    /// `BringUp` delegates to `bring_up()`. Convergent-only: never deletes
    /// live files (a `GONE` path is reported by export, not removed here).
    pub fn apply(&self, manifest: &Manifest, steps: &[BootstrapStep]) -> Result<(), PhonekitError> {
        for step in steps {
            println!("{}", format_bootstrap_step(step));
            match step {
                BootstrapStep::InstallPackages(pkgs) => {
                    let status = Command::new("pkg")
                        .arg("install")
                        .arg("-y")
                        .args(pkgs)
                        .status()
                        .map_err(|e| PhonekitError::Io(format!("spawn pkg: {e}")))?;
                    if !status.success() {
                        return Err(PhonekitError::Io(format!(
                            "pkg install failed ({} package(s))",
                            pkgs.len()
                        )));
                    }
                }
                BootstrapStep::SetupStorage => {
                    let status = Command::new("termux-setup-storage").status().map_err(|e| {
                        PhonekitError::Io(format!("spawn termux-setup-storage: {e}"))
                    })?;
                    if !status.success() {
                        return Err(PhonekitError::Io("termux-setup-storage failed".to_string()));
                    }
                }
                BootstrapStep::CopyFile {
                    source,
                    target,
                    mode,
                } => Self::copy_file(source, target, *mode)?,
                BootstrapStep::RestoreSecrets => self.restore_secrets(manifest)?,
                BootstrapStep::CloneRepo(spec) => {
                    let dest = self.home.join(&spec.path);
                    if dest.join(".git").is_dir() {
                        continue;
                    }
                    if let Some(parent) = dest.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| {
                            PhonekitError::Io(format!("mkdir {}: {e}", parent.display()))
                        })?;
                    }
                    let status = Command::new("git")
                        .args(["clone", "-b", &spec.branch, &spec.url])
                        .current_dir(dest.parent().expect("parent"))
                        .arg(&dest)
                        .status()
                        .map_err(|e| PhonekitError::Io(format!("spawn git clone: {e}")))?;
                    if !status.success() {
                        return Err(PhonekitError::Io(format!("git clone {} failed", spec.url)));
                    }
                }
                BootstrapStep::RemoveDownFile(unit) => {
                    let down = self.prefix.join("var/service").join(unit).join("down");
                    match std::fs::remove_file(&down) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => {
                            return Err(PhonekitError::Io(format!(
                                "remove {}: {e}",
                                down.display()
                            )));
                        }
                    }
                }
                BootstrapStep::BringUp => crate::bring_up()?,
                BootstrapStep::PrintChecklist(items) => {
                    for item in items {
                        println!("  - {item}");
                    }
                }
            }
        }
        Ok(())
    }

    /// Decrypt `secrets.age` with the phone age key into a temp staging dir
    /// and copy key material home. Primary restore is Mac-side
    /// (`phonekit-mac provision`, escrow key); this path needs the phone
    /// key already present (partial-loss case).
    pub fn restore_secrets(&self, manifest: &Manifest) -> Result<(), PhonekitError> {
        let secrets = manifest
            .secrets
            .as_ref()
            .ok_or_else(|| PhonekitError::Io("manifest has no [secrets] section".to_string()))?;
        let bundle = self.root.join(&secrets.bundle);
        let key = self.home.join(AGE_KEY_REL);
        if !key.is_file() {
            return Err(PhonekitError::Io(format!(
                "age key {} missing; restore via `phonekit-mac provision` \
                 (Mac escrow key) or place the key first",
                key.display()
            )));
        }
        let stage =
            std::env::temp_dir().join(format!("phonekit-dotfiles-restore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&stage);
        std::fs::create_dir_all(&stage)
            .map_err(|e| PhonekitError::Io(format!("mkdir {}: {e}", stage.display())))?;
        #[cfg(unix)]
        set_mode(&stage, 0o700);
        let tar_path = stage.join("bundle.tar");
        let result = (|| {
            let st = Command::new("age")
                .args(["-d", "-i"])
                .arg(&key)
                .arg("-o")
                .arg(&tar_path)
                .arg(&bundle)
                .status()
                .map_err(|e| PhonekitError::Io(format!("spawn age: {e}")))?;
            if !st.success() {
                return Err(PhonekitError::Io(format!(
                    "age decrypt failed for {}",
                    bundle.display()
                )));
            }
            let st = Command::new("tar")
                .args(["-xf"])
                .arg(&tar_path)
                .arg("-C")
                .arg(&stage)
                .status()
                .map_err(|e| PhonekitError::Io(format!("spawn tar: {e}")))?;
            if !st.success() {
                return Err(PhonekitError::Io("tar extract failed".to_string()));
            }
            for rel in SECRET_HOME_FILES {
                let src = stage.join("home").join(rel);
                if src.is_file() {
                    let mode = if rel.ends_with(".pub") { 0o644 } else { 0o600 };
                    Self::copy_file(&src, &self.home.join(rel), mode)?;
                }
            }
            for rel in SECRET_PREFIX_FILES {
                let src = stage.join("prefix").join(rel);
                if src.is_file() {
                    let mode = if rel.ends_with(".pub") { 0o644 } else { 0o600 };
                    Self::copy_file(&src, &self.prefix.join(rel), mode)?;
                }
            }
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&stage);
        result
    }
}

/// Result of `export`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportReport {
    pub written: Vec<String>,
    pub review_lines: Vec<String>,
}

/// `$PREFIX` derivation mirroring `status::service_dir` (home/../usr).
pub(crate) fn prefix_dir(home: &Path) -> PathBuf {
    home.parent()
        .map(|p| p.join("usr"))
        .unwrap_or_else(|| PathBuf::from("/data/data/com.termux/files/usr"))
}

impl Dotfiles {
    /// Capture live state: walk $HOME (denylist applied, symlinks skipped
    /// with `storage/` never followed) plus the two phonekit service units
    /// into `snapshot/`, regenerate `paths.toml`, refresh `packages.txt`,
    /// re-encrypt `secrets.age`. Returns written paths + review lines
    /// (NEW/GONE vs previous paths manifest) for the commit gate.
    pub fn export(&self, manifest: &Manifest) -> Result<ExportReport, PhonekitError> {
        let previous = self.load_paths().unwrap_or_default();
        let mut written = Vec::new();
        std::fs::create_dir_all(&self.root)
            .map_err(|e| PhonekitError::Io(format!("mkdir {}: {e}", self.root.display())))?;
        let snapshot_root = self.root.join(SNAPSHOT_DIR);
        let mut current: PathsManifest = PathsManifest::new();
        let mut home_files = Vec::new();
        collect_files(&self.home, "", &manifest.deny, &mut home_files);
        for (rel, abs) in &home_files {
            let key = format!("home/{rel}");
            let dest = snapshot_root.join(&key);
            copy_snapshot(abs, &dest)?;
            current.insert(key, record_of(abs)?);
            written.push(dest.display().to_string());
        }
        for unit in [crate::bringup::WATCH_SERVICE, crate::bringup::SERVE_SERVICE] {
            let abs = self.prefix.join("var/service").join(unit).join("run");
            if abs.is_file() {
                let key = format!("prefix/var/service/{unit}/run");
                let dest = snapshot_root.join(&key);
                copy_snapshot(&abs, &dest)?;
                current.insert(key, record_of(&abs)?);
                written.push(dest.display().to_string());
            }
        }
        let mut existing = Vec::new();
        collect_snapshot_files(&snapshot_root, &snapshot_root, &mut existing);
        for rel in existing {
            if !current.contains_key(&rel) {
                let _ = std::fs::remove_file(snapshot_root.join(&rel));
            }
        }
        let paths_text = toml::to_string(&current)
            .map_err(|e| PhonekitError::Io(format!("serialize paths.toml: {e}")))?;
        let paths_dest = self.root.join(PATHS_FILE);
        std::fs::write(&paths_dest, paths_text)
            .map_err(|e| PhonekitError::Io(format!("write {}: {e}", paths_dest.display())))?;
        written.push(paths_dest.display().to_string());
        match Command::new("apt-mark").arg("showmanual").output() {
            Ok(out) if out.status.success() => {
                let dest = self.root.join(PACKAGES_FILE);
                std::fs::write(&dest, &out.stdout)
                    .map_err(|e| PhonekitError::Io(format!("write {}: {e}", dest.display())))?;
                written.push(dest.display().to_string());
            }
            _ => eprintln!("export: apt-mark unavailable, packages.txt unchanged"),
        }
        if let Ok(Some(p)) = self.export_secrets(manifest) {
            written.push(p);
        }
        let prev_sizes: std::collections::BTreeMap<String, u64> =
            previous.iter().map(|(k, v)| (k.clone(), v.size)).collect();
        let curr_sizes: std::collections::BTreeMap<String, u64> =
            current.iter().map(|(k, v)| (k.clone(), v.size)).collect();
        let review = review_gate_lines(&prev_sizes, &curr_sizes);
        Ok(ExportReport {
            written,
            review_lines: review,
        })
    }

    /// Stage key material, tar, age-encrypt dual-recipient. `Ok(None)` =
    /// nothing staged or `age`/pubkeys unavailable (reported, not fatal).
    fn export_secrets(&self, manifest: &Manifest) -> Result<Option<String>, PhonekitError> {
        let Some(secrets) = &manifest.secrets else {
            return Ok(None);
        };
        self.ensure_phone_age_key();
        let mut recipients = Vec::new();
        let phone_pub = self.root.join(&secrets.pubkey);
        if phone_pub.is_file() {
            recipients.push(phone_pub);
        }
        let mac_pub = self.root.join("pubkeys/mac-age.pub");
        if mac_pub.is_file() {
            recipients.push(mac_pub);
        }
        if recipients.is_empty() {
            eprintln!("export: no age pubkeys in dotfiles root, secrets skipped");
            return Ok(None);
        }
        if Command::new("age").arg("--version").output().is_err() {
            eprintln!("export: age binary unavailable, secrets skipped");
            return Ok(None);
        }
        let stage =
            std::env::temp_dir().join(format!("phonekit-dotfiles-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&stage);
        std::fs::create_dir_all(&stage)
            .map_err(|e| PhonekitError::Io(format!("mkdir {}: {e}", stage.display())))?;
        #[cfg(unix)]
        set_mode(&stage, 0o700);
        let result = (|| {
            let mut staged = 0;
            for rel in SECRET_HOME_FILES {
                let src = self.home.join(rel);
                if src.is_file() {
                    let dst = stage.join("home").join(rel);
                    std::fs::create_dir_all(dst.parent().expect("parent"))
                        .map_err(|e| PhonekitError::Io(format!("mkdir stage: {e}")))?;
                    std::fs::copy(&src, &dst)
                        .map_err(|e| PhonekitError::Io(format!("stage {rel}: {e}")))?;
                    staged += 1;
                }
            }
            for rel in SECRET_PREFIX_FILES {
                let src = self.prefix.join(rel);
                if src.is_file() {
                    let dst = stage.join("prefix").join(rel);
                    std::fs::create_dir_all(dst.parent().expect("parent"))
                        .map_err(|e| PhonekitError::Io(format!("mkdir stage: {e}")))?;
                    std::fs::copy(&src, &dst)
                        .map_err(|e| PhonekitError::Io(format!("stage {rel}: {e}")))?;
                    staged += 1;
                }
            }
            if staged == 0 {
                return Ok(None);
            }
            let tar_path = stage.join("bundle.tar");
            let st = Command::new("tar")
                .args(["-cf"])
                .arg(&tar_path)
                .arg("-C")
                .arg(&stage)
                .args(["home", "prefix"])
                .status()
                .map_err(|e| PhonekitError::Io(format!("spawn tar: {e}")))?;
            if !st.success() {
                return Err(PhonekitError::Io("tar create failed".to_string()));
            }
            let bundle = self.root.join(&secrets.bundle);
            let mut cmd = Command::new("age");
            cmd.arg("-e");
            for r in &recipients {
                cmd.arg("-R").arg(r);
            }
            cmd.arg("-o").arg(&bundle).arg(&tar_path);
            let st = cmd
                .status()
                .map_err(|e| PhonekitError::Io(format!("spawn age: {e}")))?;
            if !st.success() {
                return Err(PhonekitError::Io("age encrypt failed".to_string()));
            }
            Ok(Some(bundle.display().to_string()))
        })();
        let _ = std::fs::remove_dir_all(&stage);
        result
    }

    /// Generate `~/.ssh/phonekit-age.key` (+ pubkey into the root) on first
    /// export when `age-keygen` is available.
    fn ensure_phone_age_key(&self) {
        let key = self.home.join(AGE_KEY_REL);
        if key.is_file() {
            return;
        }
        if let Some(parent) = key.parent() {
            let _ = std::fs::create_dir_all(parent);
            #[cfg(unix)]
            set_mode(parent, 0o700);
        }
        if Command::new("age-keygen")
            .arg("-o")
            .arg(&key)
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
            && let Ok(out) = Command::new("age-keygen").arg("-y").arg(&key).output()
        {
            let pubdest = self.root.join("pubkeys/phone-age.pub");
            if let Some(parent) = pubdest.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&pubdest, &out.stdout);
        }
    }

    /// Machine-readable drift for `phonekit-mac doctor`.
    pub fn status_json(&self, state: &BootstrapState) -> String {
        let files_missing = state
            .files
            .iter()
            .filter(|f| f.state == FileState::Missing)
            .count();
        let ok = state.files.iter().all(|f| f.state == FileState::Identical)
            && state.missing_packages.is_empty()
            && state.missing_repos.is_empty()
            && state.down_files.is_empty()
            && !state.secrets_pending;
        serde_json::json!({
            "ok": ok,
            "drift": summarize_drift(state),
            "files_missing": files_missing,
            "missing_packages": state.missing_packages,
            "missing_repos": state.missing_repos.iter().map(|r| r.name.clone()).collect::<Vec<_>>(),
            "down_files": state.down_files,
        })
        .to_string()
    }
}

fn copy_snapshot(src: &Path, dest: &Path) -> Result<(), PhonekitError> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| PhonekitError::Io(format!("mkdir {}: {e}", parent.display())))?;
    }
    std::fs::copy(src, dest).map_err(|e| {
        PhonekitError::Io(format!(
            "snapshot {} -> {}: {e}",
            src.display(),
            dest.display()
        ))
    })?;
    Ok(())
}

fn record_of(path: &Path) -> Result<PathRecord, PhonekitError> {
    let bytes = std::fs::read(path)
        .map_err(|e| PhonekitError::Io(format!("read {}: {e}", path.display())))?;
    Ok(PathRecord {
        mode: mode_of(path).unwrap_or(0o644),
        sha256: sha256_hex(&bytes),
        size: bytes.len() as u64,
    })
}

/// Recursive sorted walk collecting `(rel, abs)` regular files under
/// `dir`, skipping symlinks and denylisted paths (dirs pruned).
fn collect_files(dir: &Path, prefix: &str, deny: &[String], out: &mut Vec<(String, PathBuf)>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue; // storage/ and friends never followed
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if denied(&rel, deny) {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            collect_files(&path, &rel, deny, out);
        } else if ft.is_file() {
            out.push((rel, path));
        }
    }
}

/// Existing snapshot-relative file keys (for orphan cleanup).
fn collect_snapshot_files(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            collect_snapshot_files(root, &path, out);
        } else if ft.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

fn new_dotfiles(root: PathBuf) -> Dotfiles {
    let h = home();
    let p = prefix_dir(&h);
    Dotfiles::new(root, h, p)
}

/// `phonekit bootstrap`: observe → plan → (print plan if dry-run, else apply).
pub fn bootstrap(root: PathBuf, dry_run: bool) -> Result<(), PhonekitError> {
    let d = new_dotfiles(root);
    let manifest = d.load_manifest()?;
    let paths = d.load_paths()?;
    let state = d.observe(&manifest, &paths)?;
    let steps = plan_bootstrap(&state);
    if dry_run {
        for s in &steps {
            println!("{}", format_bootstrap_step(s));
        }
        return Ok(());
    }
    d.apply(&manifest, &steps)
}

/// `phonekit dotfiles status [--json]`.
pub fn dotfiles_status(root: PathBuf, json: bool) -> Result<String, PhonekitError> {
    let d = new_dotfiles(root);
    let manifest = d.load_manifest()?;
    let paths = d.load_paths()?;
    let state = d.observe(&manifest, &paths)?;
    if json {
        Ok(d.status_json(&state))
    } else {
        Ok(summarize_drift(&state).join("\n"))
    }
}

/// `phonekit dotfiles export`.
pub fn dotfiles_export(root: PathBuf) -> Result<ExportReport, PhonekitError> {
    let d = new_dotfiles(root);
    let manifest = d.load_manifest()?;
    d.export(&manifest)
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

fn file_hash(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|b| sha256_hex(&b))
}

#[cfg(unix)]
fn mode_of(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path)
        .ok()
        .map(|m| m.permissions().mode() & 0o7777)
}

#[cfg(not(unix))]
fn mode_of(_path: &Path) -> Option<u32> {
    None
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) {}

fn observe_file(source: &Path, target: &Path, mode: u32) -> FileState {
    if !target.is_file() {
        return FileState::Missing;
    }
    if file_hash(source) != file_hash(target) {
        return FileState::Different;
    }
    #[cfg(unix)]
    if mode_of(target) != Some(mode) {
        return FileState::WrongMode;
    }
    FileState::Identical
}

/// Installed names via `pkg list-installed`; empty when `pkg` unavailable.
fn installed_packages() -> Vec<String> {
    let Ok(out) = Command::new("pkg").arg("list-installed").output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split('/').next())
        .map(str::trim)
        .filter(|n| !n.is_empty() && *n != "Listing...")
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dotfiles(name: &str) -> (Dotfiles, PathBuf) {
        let base = std::env::temp_dir().join(format!(
            "phonekit-dotfiles-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("root");
        let home = base.join("home");
        let prefix = base.join("prefix");
        for d in [
            root.join("snapshot/home/.cargo"),
            home.clone(),
            prefix.clone(),
        ] {
            std::fs::create_dir_all(&d).expect("create temp dir");
        }
        std::fs::write(
            root.join("manifest.toml"),
            "deny = [\"target/\", \"*.log\", \".cargo/credentials.toml\"]\n\
             checklist = [\"install Termux:Boot\"]\n\
             [[repos]]\nname = \"crux\"\nurl = \"ssh://git@example.invalid/crux.git\"\npath = \"git/crux\"\n\
             [secrets]\nbundle = \"secrets.age\"\npubkey = \"pubkeys/phone-age.pub\"\n",
        )
        .expect("manifest");
        std::fs::write(root.join("packages.txt"), "rust\ngit\n").expect("packages");
        std::fs::write(
            root.join("snapshot/home/.cargo/config.toml"),
            "from-snapshot\n",
        )
        .expect("snapshot file");
        let mut paths = PathsManifest::new();
        paths.insert(
            "home/.cargo/config.toml".to_string(),
            PathRecord {
                mode: 0o644,
                sha256: sha256_hex(b"from-snapshot\n"),
                size: 14,
            },
        );
        std::fs::write(
            root.join("paths.toml"),
            toml::to_string(&paths).expect("paths toml"),
        )
        .expect("write paths");
        (Dotfiles::new(root, home, prefix), base)
    }

    #[test]
    fn manifest_and_paths_load() {
        let (d, base) = temp_dotfiles("load");
        let m = d.load_manifest().expect("manifest");
        assert_eq!(m.deny.len(), 3);
        assert_eq!(m.repos.len(), 1);
        assert_eq!(m.repos[0].branch, "main"); // serde default
        assert_eq!(m.repos[0].path, "git/crux");
        let p = d.load_paths().expect("paths");
        assert_eq!(p.len(), 1);
        assert_eq!(p["home/.cargo/config.toml"].mode, 0o644);
        assert_eq!(m.secrets.expect("secrets").bundle, "secrets.age");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn load_paths_missing_file_is_empty() {
        let (d, base) = temp_dotfiles("nopaths");
        std::fs::remove_file(d.root.join("paths.toml")).expect("remove");
        assert!(d.load_paths().expect("paths").is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn observe_reports_missing_identical_different_and_repo() {
        let (d, base) = temp_dotfiles("observe");
        let m = d.load_manifest().expect("manifest");
        let p = d.load_paths().expect("paths");
        let st = d.observe(&m, &p).expect("observe");
        assert_eq!(st.files.len(), 1);
        assert_eq!(st.files[0].state, FileState::Missing);
        assert_eq!(st.missing_repos.len(), 1);
        assert_eq!(st.missing_repos[0].name, "crux");
        assert!(!st.storage_linked);
        let target = d.home.join(".cargo/config.toml");
        std::fs::create_dir_all(target.parent().expect("parent")).expect("mkdir");
        std::fs::write(&target, "from-snapshot\n").expect("target");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644))
                .expect("chmod");
        }
        let st = d.observe(&m, &p).expect("observe");
        assert_eq!(st.files[0].state, FileState::Identical);
        std::fs::write(&target, "drifted\n").expect("drift");
        let st = d.observe(&m, &p).expect("observe");
        assert_eq!(st.files[0].state, FileState::Different);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn observe_unknown_snapshot_root_is_an_error() {
        let (d, base) = temp_dotfiles("badroot");
        let mut p = d.load_paths().expect("paths");
        p.insert(
            "nowhere/x".to_string(),
            PathRecord {
                mode: 0o644,
                sha256: "00".into(),
                size: 0,
            },
        );
        let m = d.load_manifest().expect("manifest");
        assert!(d.observe(&m, &p).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn denylist_matches_prefix_suffix_and_exact() {
        let deny = vec![
            "target/".to_string(),
            "*.log".to_string(),
            ".cargo/credentials.toml".to_string(),
        ];
        assert!(denied("target/debug/phonekit", &deny));
        assert!(denied("battery.log", &deny));
        assert!(denied(".cargo/credentials.toml", &deny));
        assert!(!denied(".cargo/config.toml", &deny));
        assert!(!denied("targets/x", &deny));
    }

    #[test]
    fn copy_file_writes_atomically_with_mode() {
        let (d, base) = temp_dotfiles("copy");
        let src = base.join("src.txt");
        let dst = base.join("deep/dst.txt");
        std::fs::write(&src, "payload").expect("write src");
        Dotfiles::copy_file(&src, &dst, 0o600).expect("copy");
        assert_eq!(std::fs::read_to_string(&dst).expect("read dst"), "payload");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&dst).expect("meta").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::write(&src, "payload2").expect("write src2");
        Dotfiles::copy_file(&src, &dst, 0o600).expect("copy2");
        assert!(base.join("deep/dst.dotfiles-bak").exists());
        let _ = d;
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn apply_copies_files_and_removes_down() {
        let (d, base) = temp_dotfiles("apply");
        let m = d.load_manifest().expect("manifest");
        d.apply(
            &m,
            &[BootstrapStep::CopyFile {
                source: d.root.join("snapshot/home/.cargo/config.toml"),
                target: d.home.join(".cargo/config.toml"),
                mode: 0o644,
            }],
        )
        .expect("apply copy");
        assert_eq!(
            std::fs::read_to_string(d.home.join(".cargo/config.toml")).expect("target"),
            "from-snapshot\n"
        );
        let down = d.prefix.join("var/service/phonekit-watch/down");
        std::fs::create_dir_all(down.parent().expect("parent")).expect("mkdir");
        std::fs::write(&down, "").expect("down");
        d.apply(
            &m,
            &[BootstrapStep::RemoveDownFile("phonekit-watch".to_string())],
        )
        .expect("apply down");
        assert!(!down.exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    #[ignore = "live: needs `age` + tar and a real keypair"]
    fn restore_secrets_round_trip_live() {
        todo!("export bundle on a temp home, wipe keys, restore, compare")
    }

    #[test]
    fn export_snapshots_home_respects_denylist_and_reviews() {
        let (d, base) = temp_dotfiles("export");
        std::fs::create_dir_all(d.home.join(".cargo")).expect("cargo dir");
        std::fs::write(d.home.join(".cargo/config.toml"), "from-snapshot\n").expect("config");
        std::fs::write(d.home.join(".bashrc"), "export EDITOR=hx\n").expect("bashrc");
        std::fs::create_dir_all(d.home.join("target/debug")).expect("target dir");
        std::fs::write(d.home.join("target/debug/x"), "junk").expect("target file");
        std::fs::write(d.home.join("battery.log"), "log\n").expect("log");
        std::fs::write(d.home.join(".cargo/credentials.toml"), "secret\n").expect("cred");
        let m = d.load_manifest().expect("manifest");
        let report = d.export(&m).expect("export");
        assert!(!d.root.join("snapshot/home/target/debug/x").exists());
        assert!(!d.root.join("snapshot/home/battery.log").exists());
        assert!(
            !d.root
                .join("snapshot/home/.cargo/credentials.toml")
                .exists()
        );
        let paths = d.load_paths().expect("paths after export");
        assert!(paths.contains_key("home/.bashrc"));
        assert!(paths.contains_key("home/.cargo/config.toml"));
        assert!(
            report
                .review_lines
                .iter()
                .any(|l| l.starts_with("NEW home/.bashrc")),
            "{:?}",
            report.review_lines
        );
        std::fs::remove_file(d.home.join(".bashrc")).expect("rm bashrc");
        let report2 = d.export(&m).expect("export2");
        assert!(!d.root.join("snapshot/home/.bashrc").exists());
        assert!(
            report2
                .review_lines
                .iter()
                .any(|l| l == "GONE home/.bashrc"),
            "{:?}",
            report2.review_lines
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn export_skips_runtime_state_files_and_prunes_old_copies() {
        let (d, base) = temp_dotfiles("runtime-state");
        // The shipped seed manifest is the deny list under test.
        let seed = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../dotfiles-seed/manifest.toml"
        ))
        .expect("read seed manifest");
        std::fs::write(d.root.join("manifest.toml"), seed).expect("install seed manifest");
        let m = d.load_manifest().expect("manifest");
        for name in [
            "termux-location-last.json",
            "owntracks-last.json",
            "owntracks-history.jsonl",
        ] {
            std::fs::write(d.home.join(name), "{}\n").expect("runtime file");
        }
        std::fs::write(d.home.join(".bashrc"), "export EDITOR=hx\n").expect("real dotfile");
        // Captured before the deny rule existed: export must prune it.
        std::fs::write(
            d.root.join("snapshot/home/termux-location-last.json"),
            "stale",
        )
        .expect("stale snapshot copy");

        d.export(&m).expect("export");

        assert!(
            !d.root
                .join("snapshot/home/termux-location-last.json")
                .exists()
        );
        assert!(d.root.join("snapshot/home/.bashrc").exists());
        let paths = d.load_paths().expect("paths");
        assert!(!paths.contains_key("home/termux-location-last.json"));
        assert!(!paths.contains_key("home/owntracks-last.json"));
        assert!(!paths.contains_key("home/owntracks-history.jsonl"));
        assert!(paths.contains_key("home/.bashrc"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn export_then_drift_then_apply_round_trip() {
        let (d, base) = temp_dotfiles("roundtrip");
        std::fs::create_dir_all(d.home.join(".cargo")).expect("cargo dir");
        std::fs::write(d.home.join(".cargo/config.toml"), "live-A\n").expect("live");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(
                d.home.join(".cargo/config.toml"),
                std::fs::Permissions::from_mode(0o644),
            )
            .expect("chmod");
        }
        let m = d.load_manifest().expect("manifest");
        d.export(&m).expect("export");
        std::fs::write(d.home.join(".cargo/config.toml"), "live-B-drift\n").expect("drift");
        let p = d.load_paths().expect("paths");
        let st = d.observe(&m, &p).expect("observe");
        let entry = st
            .files
            .iter()
            .find(|f| f.target.ends_with(".cargo/config.toml"))
            .expect("entry");
        assert_eq!(entry.state, FileState::Different);
        d.apply(
            &m,
            &[BootstrapStep::CopyFile {
                source: entry.source.clone(),
                target: entry.target.clone(),
                mode: entry.mode,
            }],
        )
        .expect("apply");
        let st = d
            .observe(&m, &d.load_paths().expect("paths"))
            .expect("observe2");
        let entry = st
            .files
            .iter()
            .find(|f| f.target.ends_with(".cargo/config.toml"))
            .expect("entry2");
        assert_eq!(entry.state, FileState::Identical);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn seed_manifest_and_paths_parse_and_sources_exist() {
        let seed = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dotfiles-seed");
        let d = Dotfiles::new(seed.clone(), seed.clone(), seed.clone());
        let m = d.load_manifest().expect("seed manifest parses");
        assert!(!m.deny.is_empty());
        assert!(m.secrets.is_some());
        let p = d.load_paths().expect("seed paths parse");
        assert!(!p.is_empty());
        for key in p.keys() {
            assert!(
                seed.join("snapshot").join(key).is_file(),
                "seed snapshot source missing: {key}"
            );
        }
    }

    #[test]
    fn status_json_reports_ok_and_missing_repo() {
        let (d, base) = temp_dotfiles("status");
        let m = d.load_manifest().expect("manifest");
        let st = d
            .observe(&m, &d.load_paths().expect("paths"))
            .expect("observe");
        let v: serde_json::Value = serde_json::from_str(&d.status_json(&st)).expect("json");
        assert_eq!(v["ok"], serde_json::json!(false));
        assert_eq!(v["files_missing"], serde_json::json!(1));
        assert_eq!(v["missing_repos"], serde_json::json!(["crux"]));
        let _ = std::fs::remove_dir_all(&base);
    }
}
