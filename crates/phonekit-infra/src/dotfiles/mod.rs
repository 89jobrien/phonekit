//! Dotfiles adapter: manifest/paths load, live-state observation, and
//! (Tasks 3-4) apply/export execution. Planning is pure in
//! `phonekit_domain::services::dotfiles`; this module owns every
//! filesystem/process effect (mirrors `bringup`).
//!
//! Apply copies, never symlinks: `config_store::save` renames over
//! `~/.phonekit.toml`, which would silently detach a symlink.

use crate::*;
use phonekit_domain::services::dotfiles::{BootstrapState, FileEntry, FileState, RepoSpec};
use phonekit_domain::PhonekitError;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const DEFAULT_DOTFILES_DIRNAME: &str = "phone-dotfiles";
const PACKAGES_FILE: &str = "packages.txt";
const PATHS_FILE: &str = "paths.toml";
const SNAPSHOT_DIR: &str = "snapshot";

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
}
