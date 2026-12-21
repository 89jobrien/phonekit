//! Integration tests (testing dimension 6): binary-level seams
//! between composition root, HTTP adapter, filesystem store.
//!
//! Each test spawns the real `phonekit` binary with `HOME=<tempdir>`
//! and a `phonekit.toml` pointing `serve_addr` at an ephemeral
//! localhost port, then waits on `/healthz` (never a fixed sleep).
//! These test the wiring, not the logic (unit/property own the logic).
//! `phonekit-mac smoke` remains the manual on-device check; these do
//! not replace it.

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

struct Server {
    child: Child,
    home: PathBuf,
    addr: String,
}

impl Server {
    fn spawn(label: &str) -> Server {
        let home = std::env::temp_dir().join(format!("phonekit-it-{}-{label}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("create temp HOME");

        // Ephemeral port: bind once to learn a free one, then hand it
        // to the server via config. Small race window, acceptable for
        // localhost CI.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        let addr = format!(
            "127.0.0.1:{}",
            listener.local_addr().expect("local addr").port()
        );
        drop(listener);

        std::fs::write(
            home.join(".phonekit.toml"),
            format!("serve_addr = \"{addr}\"\n"),
        )
        .expect("write phonekit.toml");

        let child = Command::new(env!("CARGO_BIN_EXE_phonekit"))
            .arg("serve")
            .env("HOME", &home)
            .spawn()
            .expect("spawn phonekit serve");
        let server = Server { child, home, addr };
        server.wait_ready();
        server
    }

    /// Waits until `/healthz` answers 200 `ok`.
    fn wait_ready(&self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Ok(mut stream) = TcpStream::connect(&self.addr) {
                if stream
                    .write_all(
                        b"GET /healthz HTTP/1.1\r\nHost: phonekit\r\nConnection: close\r\n\r\n",
                    )
                    .is_ok()
                {
                    let mut response = String::new();
                    if stream.read_to_string(&mut response).is_ok()
                        && response.starts_with("HTTP/1.1 200")
                        && response.ends_with("ok")
                    {
                        return;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("server not healthy at {} within 10s", self.addr);
    }

    fn request(&self, raw: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(&self.addr).expect("connect to server");
        stream.write_all(raw.as_bytes()).expect("write request");
        let mut response = String::new();
        stream.read_to_string(&mut response).expect("read response");
        let status = response
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse().ok())
            .unwrap_or(0);
        let body = response.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
        (status, body)
    }

    fn get(&self, path: &str) -> (u16, String) {
        self.request(&format!(
            "GET {path} HTTP/1.1\r\nHost: phonekit\r\nConnection: close\r\n\r\n"
        ))
    }

    fn post(&self, path: &str, content_type: &str, body: &str) -> (u16, String) {
        self.request(&format!(
            "POST {path} HTTP/1.1\r\nHost: phonekit\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ))
    }

    fn post_owntracks(&self, lat: f64, lon: f64, tst: u64) -> (u16, String) {
        self.post(
            "/owntracks",
            "application/json",
            &format!("{{\"lat\":{lat},\"lon\":{lon},\"tst\":{tst}}}"),
        )
    }

    fn history_lines(&self) -> usize {
        std::fs::read_to_string(self.home.join("owntracks-history.jsonl"))
            .map(|text| text.lines().count())
            .unwrap_or(0)
    }

    fn last_fix(&self) -> String {
        std::fs::read_to_string(self.home.join("owntracks-last.json")).unwrap_or_default()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

#[test]
fn serve_healthz_and_owntracks_dedupe_end_to_end() {
    let server = Server::spawn("dedupe");

    // Case 1: process wiring + bind.
    let (status, body) = server.get("/healthz");
    assert_eq!(status, 200);
    assert_eq!(body, "ok");

    // Case 2: two fixes within 100 ft -> one history line; a third
    // more than 100 ft away -> a second line.
    assert_eq!(server.post_owntracks(34.5, -79.3, 1000).0, 200);
    assert_eq!(server.post_owntracks(34.50001, -79.3, 1001).0, 200);
    assert_eq!(server.history_lines(), 1, "near-duplicate not recorded");
    assert_eq!(server.post_owntracks(34.6, -79.3, 1002).0, 200);
    assert_eq!(server.history_lines(), 2, "distant fix recorded");

    // Case 4: status.json sees what the handler wrote.
    let (status, body) = server.get("/status.json");
    assert_eq!(status, 200);
    assert!(
        body.contains("\"location\":{\"lat\":34.6"),
        "latest handler-written fix present in status.json: {body}"
    );
}

#[test]
fn owntracks_stale_replay_does_not_rewind_location() {
    let server = Server::spawn("stale");
    let replay = "{\"lat\":35.0,\"lon\":-79.0,\"tst\":2000}";
    assert_eq!(server.post("/owntracks", "application/json", replay).0, 200);
    assert_eq!(server.history_lines(), 1);
    let stored = server.last_fix();

    // Same fix re-posted verbatim (OwnTracks retained-cache replay).
    assert_eq!(server.post("/owntracks", "application/json", replay).0, 200);
    assert_eq!(server.history_lines(), 1, "replay must not append history");
    assert_eq!(server.last_fix(), stored, "replay must not rewind last fix");
}

#[test]
fn settings_post_reads_body_larger_than_one_read_chunk() {
    // Regression: a single 8 KiB read truncated request bodies, so a
    // settings POST larger than one chunk was silently cut short.
    let server = Server::spawn("large-body");
    let long_name = "x".repeat(9_000);
    let (status, _) = server.post(
        "/settings",
        "application/x-www-form-urlencoded",
        &format!("device_name={long_name}"),
    );
    assert_eq!(status, 200);
    let toml = std::fs::read_to_string(server.home.join(".phonekit.toml"))
        .expect("settings handler wrote the config file");
    assert!(
        toml.contains(&long_name),
        "the full 9 KB device_name survived the body read"
    );
}

#[test]
fn settings_post_clamps_and_writes_toml_end_to_end() {
    let server = Server::spawn("settings");
    let (status, _) = server.post(
        "/settings",
        "application/x-www-form-urlencoded",
        "watch_quiet_secs=99999",
    );
    assert_eq!(status, 200);
    let toml = std::fs::read_to_string(server.home.join(".phonekit.toml"))
        .expect("settings handler wrote the config file");
    assert!(
        toml.contains("watch_quiet_secs = 3600"),
        "quiet seconds clamped to 3600, got:\n{toml}"
    );
}
