//! Route-policy (default-deny posture) tests for the phone HTTP surface.
//!
//! Spawns the real binary with a temp HOME and probes (method, path) pairs:
//! mutating hooks are POST-only, unrouted and traversal paths are 404, and
//! the settings POST round-trips into the config file. Black-box on
//! purpose: internal refactors (HttpServer extraction) must not change the
//! policy this asserts.
//!
//! Known laxity documented here, deliberately NOT asserted as desired:
//! `/healthz` and `/hook/battery` have no method gate today
//! (TODO(policy) in `crates/phonekit-infra/src/http/mod.rs`).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Kills the spawned `phonekit serve` on drop (including on panic).
struct ServeGuard(Child);

impl Drop for ServeGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .expect("bind ephemeral")
        .local_addr()
        .expect("local addr")
        .port()
}

/// Raw HTTP/1.0 request; (0, "") when the server is not accepting yet.
fn request(port: u16, method: &str, path: &str, body: &str) -> (u16, String) {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        return (0, String::new());
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let req = format!(
        "{method} {path} HTTP/1.0\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return (0, String::new());
    }
    let mut buf = String::new();
    let _ = stream.read_to_string(&mut buf);
    let code = buf
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    (code, buf)
}

fn spawn_serve(name: &str) -> (ServeGuard, u16, PathBuf) {
    let port = free_port();
    let home = std::env::temp_dir().join(format!(
        "phonekit-route-policy-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).expect("home");
    std::fs::write(
        home.join(".phonekit.toml"),
        format!("device_name = \"PolicyTest\"\nserve_addr = \"127.0.0.1:{port}\"\n"),
    )
    .expect("write config");
    let child = Command::new(env!("CARGO_BIN_EXE_phonekit"))
        .args(["serve"])
        .env("HOME", &home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn phonekit serve");
    let guard = ServeGuard(child);
    let deadline = Instant::now() + Duration::from_secs(15);
    while request(port, "GET", "/healthz", "").0 != 200 {
        assert!(Instant::now() < deadline, "serve never answered /healthz");
        std::thread::sleep(Duration::from_millis(100));
    }
    (guard, port, home)
}

#[test]
fn hooks_are_post_only_and_unrouted_paths_are_404() {
    let (_guard, port, home) = spawn_serve("matrix");
    // Default-deny posture: mutating hooks reject GET with 405.
    for path in ["/hook/checkin", "/hook/clip", "/hook/sync", "/owntracks"] {
        assert_eq!(request(port, "GET", path, "").0, 405, "GET {path}");
    }
    // Anything not routed is 404, including traversal attempts.
    for path in [
        "/nonexistent",
        "/tile/99/0/0.png",
        "/thumb/../../etc/hosts",
        "/img/../.phonekit.toml",
        "/notes/../../etc/hosts",
    ] {
        assert_eq!(request(port, "GET", path, "").0, 404, "GET {path}");
    }
    // Read-only pages answer 200.
    for path in [
        "/",
        "/status.json",
        "/settings",
        "/map",
        "/notes",
        "/gallery",
    ] {
        assert_eq!(request(port, "GET", path, "").0, 200, "GET {path}");
    }
    // A garbage OwnTracks POST is accepted (no retry storm) but never stored.
    assert_eq!(request(port, "POST", "/owntracks", "{\"foo\":1}").0, 200);
    assert!(!home.join("owntracks-last.json").exists());
}

#[test]
fn settings_post_round_trips_into_config() {
    let (_guard, port, home) = spawn_serve("settings");
    let (code, _) = request(port, "POST", "/settings", "device_name=PolicyRenamed");
    assert_eq!(code, 200);
    let toml = std::fs::read_to_string(home.join(".phonekit.toml")).expect("config after save");
    assert!(toml.contains("device_name = \"PolicyRenamed\""), "{toml}");
}

#[test]
fn healthz_reports_ok() {
    let (_guard, port, _home) = spawn_serve("healthz");
    let (code, body) = request(port, "GET", "/healthz", "");
    assert_eq!(code, 200);
    assert!(body.trim_end().ends_with("ok"), "{body}");
}
