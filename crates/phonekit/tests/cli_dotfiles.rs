//! Binary-spawn tests for `phonekit bootstrap` / `dotfiles` (dry-run and
//! status only: no Termux hardware needed). Live apply is proven by
//! `phonekit-mac provision` + `doctor` on-device.

use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture(name: &str) -> (PathBuf, PathBuf) {
    let base = std::env::temp_dir().join(format!(
        "phonekit-cli-dotfiles-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    let home = base.join("home");
    let root = base.join("dotfiles");
    std::fs::create_dir_all(root.join("snapshot/home")).expect("snapshot home");
    std::fs::create_dir_all(&home).expect("home");
    std::fs::write(
        root.join("manifest.toml"),
        "deny = []\nchecklist = [\"install Termux:Boot\"]\n",
    )
    .expect("manifest");
    std::fs::write(root.join("packages.txt"), "").expect("packages");
    std::fs::write(
        root.join("snapshot/home/.phonekit.toml"),
        "device_name = \"T\"\n",
    )
    .expect("snapshot file");
    std::fs::write(
        root.join("paths.toml"),
        "\"home/.phonekit.toml\" = { mode = 384, sha256 = \"00\", size = 16 }\n",
    )
    .expect("paths");
    (home, root)
}

fn run(home: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_phonekit"))
        .args(args)
        .env("HOME", home)
        .output()
        .expect("spawn phonekit");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string(),
    )
}

#[test]
fn bootstrap_dry_run_prints_plan_without_applying() {
    let (home, root) = fixture("dryrun");
    let root_s = root.display().to_string();
    let (ok, out) = run(&home, &["bootstrap", "--dry-run", "--from", &root_s]);
    assert!(ok, "bootstrap --dry-run failed: {out}");
    assert!(out.contains("phonekit up"), "plan missing bring-up: {out}");
    assert!(
        out.contains("print android-app checklist"),
        "plan missing checklist: {out}"
    );
    assert!(
        !home.join(".phonekit.toml").exists(),
        "dry-run must not write targets"
    );
    let _ = std::fs::remove_dir_all(home.parent().expect("base"));
}

#[test]
fn dotfiles_status_reports_missing_file() {
    let (home, root) = fixture("status");
    let root_s = root.display().to_string();
    let (ok, out) = run(&home, &["dotfiles", "status", "--from", &root_s]);
    assert!(ok, "dotfiles status failed: {out}");
    assert!(
        out.contains("MISSING"),
        "expected MISSING drift line: {out}"
    );
    assert!(
        out.contains(".phonekit.toml"),
        "expected target path: {out}"
    );
    let _ = std::fs::remove_dir_all(home.parent().expect("base"));
}
