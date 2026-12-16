//! `phonekit up`: one-subcommand bring-up for the phone.
//!
//! Revives the stack after the Termux uid was frozen/killed (Samsung
//! battery management) or after a Termux session ended: take a wake
//! lock, make sure runsvdir supervises $PREFIX/var/service, `sv up`
//! the phonekit-watch/phonekit-serve units (or spawn the subcommands
//! directly when no service units exist), then verify /healthz.
//!
//! Planning is pure (`plan_up`) so cold/warm phone states are unit
//! tested; execution is the thin process/network shell in `bring_up`.

use phonekit_domain::PhonekitError;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const WATCH_SERVICE: &str = "phonekit-watch";
pub const SERVE_SERVICE: &str = "phonekit-serve";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpStep {
    /// `termux-wake-lock` so Samsung does not freeze the uid again.
    WakeLock,
    /// Spawn a detached runsvdir over the given service directory.
    StartRunsvdir(PathBuf),
    /// `sv up <units>` (unit names, e.g. phonekit-serve).
    SvUp(Vec<&'static str>),
    /// Spawn `phonekit <watch|serve>` detached (outputs to a log file).
    SpawnService(&'static str),
    /// Poll GET /healthz at this socket address until it answers "ok".
    VerifyHealth(String),
}

#[derive(Debug, Clone)]
pub struct UpState {
    pub wake_lock_available: bool,
    pub runsvdir_running: bool,
    pub runsvdir_available: bool,
    pub sv_available: bool,
    pub watch_service: bool,
    pub serve_service: bool,
    pub service_dir: PathBuf,
    pub probe_addr: String,
}

/// Map a wildcard bind address to the loopback address a local probe
/// should connect to; anything else is probed as configured.
pub fn health_probe_addr(serve_addr: &str) -> String {
    match serve_addr.rsplit_once(':') {
        Some(("0.0.0.0", port)) => format!("127.0.0.1:{port}"),
        Some(("[::]", port)) => format!("[::1]:{port}"),
        _ => serve_addr.to_string(),
    }
}

fn subcommand_for(unit: &str) -> &'static str {
    if unit == WATCH_SERVICE {
        "watch"
    } else {
        "serve"
    }
}

/// Ordered bring-up steps for the observed phone state.
pub fn plan_up(state: &UpState) -> Vec<UpStep> {
    let mut steps = Vec::new();
    if state.wake_lock_available {
        steps.push(UpStep::WakeLock);
    }
    let units = [
        (state.watch_service, WATCH_SERVICE),
        (state.serve_service, SERVE_SERVICE),
    ];
    let present: Vec<&'static str> = units
        .iter()
        .filter(|(present, _)| *present)
        .map(|(_, name)| *name)
        .collect();
    let can_supervise = state.sv_available || state.runsvdir_available;
    if !present.is_empty() && can_supervise {
        if !state.runsvdir_running && state.runsvdir_available {
            steps.push(UpStep::StartRunsvdir(state.service_dir.clone()));
        }
        if state.sv_available {
            steps.push(UpStep::SvUp(present.clone()));
        }
    }
    // No usable supervision for a present unit, or no unit at all:
    // run the subcommand directly, detached.
    if !can_supervise {
        for unit in &present {
            steps.push(UpStep::SpawnService(subcommand_for(unit)));
        }
    }
    for (present, unit) in units {
        if !present {
            steps.push(UpStep::SpawnService(subcommand_for(unit)));
        }
    }
    steps.push(UpStep::VerifyHealth(state.probe_addr.clone()));
    steps
}

fn which_in_path(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| dir.join(name).is_file())
}

fn process_running(name: &str) -> bool {
    Command::new("pgrep")
        .arg("-x")
        .arg(name)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn observe() -> UpState {
    let service_dir = crate::status::service_dir();
    UpState {
        wake_lock_available: which_in_path("termux-wake-lock"),
        runsvdir_running: process_running("runsvdir"),
        runsvdir_available: which_in_path("runsvdir"),
        sv_available: which_in_path("sv"),
        watch_service: service_dir.join(WATCH_SERVICE).is_dir(),
        serve_service: service_dir.join(SERVE_SERVICE).is_dir(),
        probe_addr: health_probe_addr(&crate::http::serve_addr()),
        service_dir,
    }
}

fn spawn_detached(cmd: &mut Command) -> std::io::Result<std::process::Child> {
    // Own process group: survive the Termux session that launched us
    // being closed, instead of dying with its foreground group.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn()
}

fn log_stdio(path: &std::path::Path) -> (Stdio, Stdio) {
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        Ok(file) => match file.try_clone() {
            Ok(err) => (Stdio::from(file), Stdio::from(err)),
            Err(_) => (Stdio::null(), Stdio::null()),
        },
        Err(_) => (Stdio::null(), Stdio::null()),
    }
}

fn health_ok(addr: &str) -> bool {
    let Ok(mut addrs) = addr.to_socket_addrs() else {
        return false;
    };
    let Some(sa) = addrs.next() else {
        return false;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&sa, Duration::from_secs(2)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    if stream.write_all(b"GET /healthz HTTP/1.0\r\n\r\n").is_err() {
        return false;
    }
    let mut buf = String::new();
    let mut chunk = [0u8; 256];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.push_str(&String::from_utf8_lossy(&chunk[..n]));
                if buf.len() > 1024 {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    buf.split("\r\n\r\n").nth(1).unwrap_or("").trim() == "ok"
}

fn wait_healthy(addr: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if health_ok(addr) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Bring the phone stack up: wake-lock, supervision, services, verify.
pub fn bring_up() -> Result<(), PhonekitError> {
    let state = observe();
    for step in plan_up(&state) {
        match step {
            UpStep::WakeLock => {
                let ok = Command::new("termux-wake-lock")
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                println!(
                    "up: wake-lock {}",
                    if ok { "ok" } else { "failed (continuing)" }
                );
            }
            UpStep::StartRunsvdir(dir) => {
                let mut cmd = Command::new("runsvdir");
                cmd.arg(&dir)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                match spawn_detached(&mut cmd) {
                    Ok(child) => println!("up: runsvdir started (pid {})", child.id()),
                    Err(e) => eprintln!("up: runsvdir start failed: {e}"),
                }
            }
            UpStep::SvUp(names) => {
                let ok = Command::new("sv")
                    .env("SVDIR", &state.service_dir)
                    .arg("up")
                    .args(&names)
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                println!(
                    "up: sv up {} {}",
                    names.join(" "),
                    if ok { "ok" } else { "FAILED" }
                );
            }
            UpStep::SpawnService(kind) => {
                let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("phonekit"));
                let log_path = crate::home().join(format!("phonekit-{kind}.log"));
                let (stdout, stderr) = log_stdio(&log_path);
                let mut cmd = Command::new(exe);
                cmd.arg(kind)
                    .stdin(Stdio::null())
                    .stdout(stdout)
                    .stderr(stderr);
                match spawn_detached(&mut cmd) {
                    Ok(child) => println!(
                        "up: spawned phonekit {kind} (pid {}, log {})",
                        child.id(),
                        log_path.display()
                    ),
                    Err(e) => eprintln!("up: spawn phonekit {kind} failed: {e}"),
                }
            }
            UpStep::VerifyHealth(addr) => {
                if wait_healthy(&addr) {
                    println!("up: healthz ok at {addr}");
                    return Ok(());
                }
                return Err(PhonekitError::Io(format!(
                    "phonekit up: /healthz never answered at {addr}; \
                     check `sv status {}`",
                    state.service_dir.display()
                )));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(
        wake: bool,
        runsvdir_running: bool,
        runsvdir_available: bool,
        sv_available: bool,
        watch: bool,
        serve: bool,
    ) -> UpState {
        UpState {
            wake_lock_available: wake,
            runsvdir_running,
            runsvdir_available,
            sv_available,
            watch_service: watch,
            serve_service: serve,
            service_dir: PathBuf::from("/data/data/com.termux/files/usr/var/service"),
            probe_addr: "127.0.0.1:8399".to_string(),
        }
    }

    #[test]
    fn cold_phone_starts_runsvdir_then_sv_up_both_services() {
        let s = state(true, false, true, true, true, true);
        assert_eq!(
            plan_up(&s),
            vec![
                UpStep::WakeLock,
                UpStep::StartRunsvdir(s.service_dir.clone()),
                UpStep::SvUp(vec!["phonekit-watch", "phonekit-serve"]),
                UpStep::VerifyHealth("127.0.0.1:8399".to_string()),
            ]
        );
    }

    #[test]
    fn warm_phone_skips_runsvdir_start() {
        let s = state(true, true, true, true, true, true);
        assert_eq!(
            plan_up(&s),
            vec![
                UpStep::WakeLock,
                UpStep::SvUp(vec!["phonekit-watch", "phonekit-serve"]),
                UpStep::VerifyHealth("127.0.0.1:8399".to_string()),
            ]
        );
    }

    #[test]
    fn missing_wake_lock_binary_skips_wake_step() {
        let s = state(false, false, true, true, true, true);
        assert_eq!(
            plan_up(&s),
            vec![
                UpStep::StartRunsvdir(s.service_dir.clone()),
                UpStep::SvUp(vec!["phonekit-watch", "phonekit-serve"]),
                UpStep::VerifyHealth("127.0.0.1:8399".to_string()),
            ]
        );
    }

    #[test]
    fn present_services_without_supervision_spawn_directly() {
        let s = state(true, false, false, false, true, true);
        assert_eq!(
            plan_up(&s),
            vec![
                UpStep::WakeLock,
                UpStep::SpawnService("watch"),
                UpStep::SpawnService("serve"),
                UpStep::VerifyHealth("127.0.0.1:8399".to_string()),
            ]
        );
    }

    #[test]
    fn missing_service_dirs_spawn_directly() {
        let s = state(true, false, true, true, false, false);
        assert_eq!(
            plan_up(&s),
            vec![
                UpStep::WakeLock,
                UpStep::SpawnService("watch"),
                UpStep::SpawnService("serve"),
                UpStep::VerifyHealth("127.0.0.1:8399".to_string()),
            ]
        );
    }

    #[test]
    fn only_missing_service_spawns_directly() {
        let s = state(true, true, true, true, true, false);
        assert_eq!(
            plan_up(&s),
            vec![
                UpStep::WakeLock,
                UpStep::SvUp(vec!["phonekit-watch"]),
                UpStep::SpawnService("serve"),
                UpStep::VerifyHealth("127.0.0.1:8399".to_string()),
            ]
        );
    }

    #[test]
    fn health_probe_addr_maps_wildcard_binds_to_loopback() {
        assert_eq!(health_probe_addr("0.0.0.0:8399"), "127.0.0.1:8399");
        assert_eq!(health_probe_addr("[::]:8399"), "[::1]:8399");
        assert_eq!(health_probe_addr("100.72.96.9:8399"), "100.72.96.9:8399");
        assert_eq!(health_probe_addr("127.0.0.1:8399"), "127.0.0.1:8399");
    }
}
