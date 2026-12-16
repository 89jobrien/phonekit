//! Pure bootstrap planning for `phonekit bootstrap`: given an observed
//! snapshot of the phone (packages, files, repos, secrets), decide the
//! ordered steps to converge it on the dotfiles snapshot. Execution is
//! the infra adapter's job (mirrors `bringup::plan_up`).

use std::collections::BTreeMap;
use std::path::PathBuf;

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

/// One convergence step. `BringUp` delegates to `bring_up()` (which
/// verifies `/healthz`), so there is no separate verify step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootstrapStep {
    InstallPackages(Vec<String>),
    SetupStorage,
    CopyFile {
        source: PathBuf,
        target: PathBuf,
        mode: u32,
    },
    RestoreSecrets,
    CloneRepo(RepoSpec),
    RemoveDownFile(String),
    BringUp,
    PrintChecklist(Vec<String>),
}

/// Ordered convergence steps: packages, storage link, copies (paths order),
/// secrets, repo clones, `down`-file removal, bring-up, checklist.
/// Clones come after secrets so SSH git auth uses the restored key.
pub fn plan_bootstrap(state: &BootstrapState) -> Vec<BootstrapStep> {
    let mut steps = Vec::new();
    if !state.missing_packages.is_empty() {
        steps.push(BootstrapStep::InstallPackages(
            state.missing_packages.clone(),
        ));
    }
    if !state.storage_linked {
        steps.push(BootstrapStep::SetupStorage);
    }
    for f in &state.files {
        if f.state != FileState::Identical {
            steps.push(BootstrapStep::CopyFile {
                source: f.source.clone(),
                target: f.target.clone(),
                mode: f.mode,
            });
        }
    }
    if state.secrets_pending {
        steps.push(BootstrapStep::RestoreSecrets);
    }
    for r in &state.missing_repos {
        steps.push(BootstrapStep::CloneRepo(r.clone()));
    }
    for unit in &state.down_files {
        steps.push(BootstrapStep::RemoveDownFile(unit.clone()));
    }
    steps.push(BootstrapStep::BringUp);
    if !state.checklist.is_empty() {
        steps.push(BootstrapStep::PrintChecklist(state.checklist.clone()));
    }
    steps
}

/// Dry-run/executor shared rendering: one shell-like line per step.
pub fn format_bootstrap_step(step: &BootstrapStep) -> String {
    match step {
        BootstrapStep::InstallPackages(pkgs) => format!("pkg install -y {}", pkgs.join(" ")),
        BootstrapStep::SetupStorage => "termux-setup-storage".to_string(),
        BootstrapStep::CopyFile {
            source,
            target,
            mode,
        } => format!(
            "install -m {mode:04o} {} -> {}",
            source.display(),
            target.display()
        ),
        BootstrapStep::RestoreSecrets => "restore secrets.age (age decrypt)".to_string(),
        BootstrapStep::CloneRepo(r) => {
            format!("git clone -b {} {} {}", r.branch, r.url, r.path.display())
        }
        BootstrapStep::RemoveDownFile(unit) => {
            format!("remove $PREFIX/var/service/{unit}/down")
        }
        BootstrapStep::BringUp => "phonekit up".to_string(),
        BootstrapStep::PrintChecklist(_) => "print android-app checklist".to_string(),
    }
}

/// One-line-per-problem drift lines, `OK` for converged files.
pub fn summarize_drift(state: &BootstrapState) -> Vec<String> {
    let mut lines = Vec::new();
    for f in &state.files {
        let tag = match f.state {
            FileState::Identical => "OK",
            FileState::Missing => "MISSING",
            FileState::Different => "DIFF",
            FileState::WrongMode => "MODE",
        };
        lines.push(format!("{tag} {}", f.target.display()));
    }
    for p in &state.missing_packages {
        lines.push(format!("PKG-MISSING {p}"));
    }
    for r in &state.missing_repos {
        lines.push(format!("MISSING-REPO {} {}", r.name, r.path.display()));
    }
    for u in &state.down_files {
        lines.push(format!("DOWN {u}"));
    }
    if state.secrets_pending {
        lines.push("SECRETS-PENDING secrets.age".to_string());
    }
    lines
}

/// Export review gate: paths newly captured (`NEW`, with size) then paths
/// no longer captured (`GONE`), each sorted by path. Size-only changes to
/// known paths are not reported.
pub fn review_gate_lines(
    previous: &BTreeMap<String, u64>,
    current: &BTreeMap<String, u64>,
) -> Vec<String> {
    let mut lines = Vec::new();
    for (path, size) in current {
        if !previous.contains_key(path) {
            lines.push(format!("NEW {path} ({size} bytes)"));
        }
    }
    for path in previous.keys() {
        if !current.contains_key(path) {
            lines.push(format!("GONE {path}"));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn entry(target: &str, state: FileState) -> FileEntry {
        FileEntry {
            source: PathBuf::from("snapshot/home").join(target.trim_start_matches('/')),
            target: PathBuf::from(target),
            mode: 0o644,
            state,
        }
    }

    fn repo(name: &str) -> RepoSpec {
        RepoSpec {
            name: name.to_string(),
            url: format!("https://github.com/89jobrien/{name}.git"),
            path: PathBuf::from("git").join(name),
            branch: "develop".to_string(),
        }
    }

    fn state(
        missing: &[&str],
        files: Vec<FileEntry>,
        repos: Vec<RepoSpec>,
        down: &[&str],
        secrets_pending: bool,
    ) -> BootstrapState {
        BootstrapState {
            missing_packages: missing.iter().map(|s| s.to_string()).collect(),
            storage_linked: true,
            files,
            missing_repos: repos,
            down_files: down.iter().map(|s| s.to_string()).collect(),
            secrets_pending,
            checklist: vec!["install Termux:Boot".to_string()],
        }
    }

    #[test]
    fn cold_phone_plans_every_step_in_order() {
        let mut s = state(
            &["rust", "git"],
            vec![entry("/home/.phonekit.toml", FileState::Missing)],
            vec![repo("phonekit")],
            &["phonekit-watch"],
            true,
        );
        s.storage_linked = false;
        assert_eq!(
            plan_bootstrap(&s),
            vec![
                BootstrapStep::InstallPackages(vec!["rust".into(), "git".into()]),
                BootstrapStep::SetupStorage,
                BootstrapStep::CopyFile {
                    source: PathBuf::from("snapshot/home/home/.phonekit.toml"),
                    target: PathBuf::from("/home/.phonekit.toml"),
                    mode: 0o644,
                },
                BootstrapStep::RestoreSecrets,
                BootstrapStep::CloneRepo(repo("phonekit")),
                BootstrapStep::RemoveDownFile("phonekit-watch".to_string()),
                BootstrapStep::BringUp,
                BootstrapStep::PrintChecklist(vec!["install Termux:Boot".to_string()]),
            ]
        );
    }

    #[test]
    fn warm_phone_only_brings_up_and_prints_checklist() {
        let s = state(
            &[],
            vec![entry("/home/.phonekit.toml", FileState::Identical)],
            vec![],
            &[],
            false,
        );
        assert_eq!(
            plan_bootstrap(&s),
            vec![
                BootstrapStep::BringUp,
                BootstrapStep::PrintChecklist(vec!["install Termux:Boot".to_string()]),
            ]
        );
    }

    #[test]
    fn clone_repo_formats_as_git_clone_line() {
        let spec = repo("crux");
        assert_eq!(
            format_bootstrap_step(&BootstrapStep::CloneRepo(spec.clone())),
            format!(
                "git clone -b {} {} {}",
                spec.branch,
                spec.url,
                spec.path.display()
            )
        );
    }

    #[test]
    fn format_step_renders_shell_lines() {
        assert_eq!(
            format_bootstrap_step(&BootstrapStep::InstallPackages(vec!["rust".into()])),
            "pkg install -y rust"
        );
        assert_eq!(
            format_bootstrap_step(&BootstrapStep::SetupStorage),
            "termux-setup-storage"
        );
        assert_eq!(
            format_bootstrap_step(&BootstrapStep::CopyFile {
                source: PathBuf::from("snapshot/home/.cargo/config.toml"),
                target: PathBuf::from("/home/.cargo/config.toml"),
                mode: 0o644,
            }),
            "install -m 0644 snapshot/home/.cargo/config.toml -> /home/.cargo/config.toml"
        );
        assert_eq!(
            format_bootstrap_step(&BootstrapStep::RestoreSecrets),
            "restore secrets.age (age decrypt)"
        );
        assert_eq!(
            format_bootstrap_step(&BootstrapStep::RemoveDownFile("phonekit-serve".to_string())),
            "remove $PREFIX/var/service/phonekit-serve/down"
        );
        assert_eq!(
            format_bootstrap_step(&BootstrapStep::BringUp),
            "phonekit up"
        );
        assert_eq!(
            format_bootstrap_step(&BootstrapStep::PrintChecklist(vec!["x".into()])),
            "print android-app checklist"
        );
    }

    #[test]
    fn drift_summary_tags_each_problem() {
        let s = state(
            &["rust"],
            vec![
                entry("/a", FileState::Identical),
                entry("/b", FileState::Missing),
                entry("/c", FileState::Different),
                entry("/d", FileState::WrongMode),
            ],
            vec![repo("crux")],
            &["phonekit-watch"],
            true,
        );
        assert_eq!(
            summarize_drift(&s),
            vec![
                "OK /a".to_string(),
                "MISSING /b".to_string(),
                "DIFF /c".to_string(),
                "MODE /d".to_string(),
                "PKG-MISSING rust".to_string(),
                "MISSING-REPO crux git/crux".to_string(),
                "DOWN phonekit-watch".to_string(),
                "SECRETS-PENDING secrets.age".to_string(),
            ]
        );
    }

    #[test]
    fn review_gate_lists_new_then_gone_sorted() {
        let prev: BTreeMap<String, u64> = [
            ("home/.bashrc".to_string(), 10),
            ("home/old.txt".to_string(), 5),
        ]
        .into_iter()
        .collect();
        let curr: BTreeMap<String, u64> = [
            ("home/.bashrc".to_string(), 12),
            ("home/.cargo/config.toml".to_string(), 99),
            ("home/new-dir/x.bin".to_string(), 2048),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            review_gate_lines(&prev, &curr),
            vec![
                "NEW home/.cargo/config.toml (99 bytes)".to_string(),
                "NEW home/new-dir/x.bin (2048 bytes)".to_string(),
                "GONE home/old.txt".to_string(),
            ]
        );
    }
}
