use sha2::{Digest, Sha256};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

fn run_output(cmd: &str, args: &[&str]) -> String {
    Command::new(cmd)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

fn extract_between(text: &str, start: &str, end: &str) -> Option<String> {
    let i = text.find(start)? + start.len();
    let j = text[i..].find(end)? + i;
    Some(text[i..j].to_string())
}

fn sha256_hex(s: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(s.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn check(name: &str, ok: bool, detail: &str) -> bool {
    println!("{} {name} ({detail})", if ok { "UP  " } else { "DOWN" });
    ok
}

fn doctor() -> bool {
    let mut all = true;
    let ts = !run_output("pgrep", &["-f", "tailscaled --tun=userspace"])
        .trim()
        .is_empty();
    all &= check("tailscaled userspace daemon", ts, "pgrep");
    let sup = !run_output("pgrep", &["-f", "tailscale/tunnel.sh"])
        .trim()
        .is_empty()
        || !run_output("pgrep", &["-f", "phonekit-mac tunnel"])
            .trim()
            .is_empty();
    all &= check("tunnel supervisor", sup, "phonekit-mac tunnel");
    let listener = "127.0.0.1:8399"
        .to_socket_addrs()
        .ok()
        .and_then(|mut a| a.next())
        .map(|addr| TcpStream::connect_timeout(&addr, Duration::from_secs(2)).is_ok())
        .unwrap_or(false);
    all &= check("tunnel listener :8399", listener, "localhost:8399");
    let health = run_output("curl", &["-s", "-m", "5", "http://127.0.0.1:8399/healthz"]);
    all &= check("page via tunnel", health.trim() == "ok", "GET /healthz");
    let status_raw = run_output(
        "curl",
        &["-s", "-m", "5", "http://127.0.0.1:8399/status.json"],
    );
    let device = serde_json::from_str::<serde_json::Value>(&status_raw)
        .ok()
        .and_then(|v| v["device_name"].as_str().map(|s| s.to_string()));
    all &= check(
        "phone status.json",
        device.is_some(),
        device.as_deref().unwrap_or("no response"),
    );
    let plugin = home().join(".swiftbar/plugins/phonekit.30s.sh");
    all &= check("swiftbar plugin", plugin.exists(), "installed");
    let cron = run_output("crontab", &["-l"]);
    let cron_ok = cron.contains("pregen-thumbs.sh") || cron.contains("phonekit-mac pregen");
    all &= check("pregen cron", cron_ok, "crontab");
    let syncthing_ok = (|| -> Option<bool> {
        let cfgtext =
            std::fs::read_to_string(home().join(".tailscale/syncthing-mac/config.xml")).ok()?;
        let key = extract_between(&cfgtext, "<apikey>", "</apikey>")?;
        let out = run_output(
            "curl",
            &[
                "-s",
                "-m",
                "5",
                "-H",
                &format!("X-API-Key: {key}"),
                "http://127.0.0.1:8384/rest/system/ping",
            ],
        );
        Some(out.contains("\"pong\""))
    })()
    .unwrap_or(false);
    all &= check("syncthing (Mac)", syncthing_ok, "REST ping");
    println!(
        "{}",
        if all {
            "ALL UP"
        } else {
            "SOME DOWN (see above)"
        }
    );
    all
}

fn pregen() -> bool {
    let mirror = home().join(".tailscale/phone-photos");
    let cache = home().join(".tailscale/thumb-cache-mac");
    if std::fs::create_dir_all(&cache).is_err() {
        eprintln!("cannot create thumb cache dir");
        return false;
    }
    let mut generated = 0;
    let mut skipped = 0;
    let mut stack = vec![mirror.clone()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let is_img = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| {
                    matches!(
                        e.to_ascii_lowercase().as_str(),
                        "jpg" | "jpeg" | "png" | "heic"
                    )
                })
                .unwrap_or(false);
            if !is_img {
                continue;
            }
            let Ok(rel) = path.strip_prefix(&mirror) else {
                continue;
            };
            let out = cache.join(format!("{}.jpg", sha256_hex(&rel.display().to_string())));
            if out.exists() {
                skipped += 1;
                continue;
            }
            let ok = Command::new("sips")
                .args([
                    "-Z",
                    "480",
                    "-s",
                    "format",
                    "jpeg",
                    &path.to_string_lossy(),
                    "--out",
                    &out.to_string_lossy(),
                ])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if ok {
                generated += 1;
            }
        }
    }
    let ssh_config = home().join(".tailscale/ssh-phone-config");
    let _ = Command::new("ssh")
        .args([
            "-F",
            &ssh_config.to_string_lossy(),
            "phone",
            "mkdir -p ~/thumb-cache",
        ])
        .status();
    let cache_arg = format!("{}/", cache.display());
    let ok = Command::new("rsync")
        .args([
            "-a",
            "-e",
            &format!("ssh -F {}", ssh_config.display()),
            &cache_arg,
            "phone:thumb-cache/",
        ])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    println!("pregen: generated {generated}, skipped {skipped}, rsync_ok={ok}");
    ok
}

fn status() -> bool {
    let raw = run_output(
        "curl",
        &["-s", "-m", "10", "http://127.0.0.1:8399/status.json"],
    );
    match serde_json::from_str::<serde_json::Value>(&raw) {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or(raw));
            true
        }
        Err(_) => {
            eprintln!("status.json unreachable or invalid");
            false
        }
    }
}

fn tunnel() -> ! {
    let ssh_config = home().join(".tailscale/ssh-phone-config");
    loop {
        let phone_ip = conf_value("phone_ip");
        let phone_port = conf_value("phone_port");
        let spec = format!(
            "8399:{}:{}",
            if phone_ip.is_empty() {
                "100.72.96.9"
            } else {
                &phone_ip
            },
            if phone_port.is_empty() {
                "8399"
            } else {
                &phone_port
            }
        );
        let _ = Command::new("ssh")
            .args([
                "-F",
                &ssh_config.to_string_lossy(),
                "-N",
                "-L",
                &spec,
                "-o",
                "ServerAliveInterval=30",
                "-o",
                "ServerAliveCountMax=3",
                "-o",
                "ExitOnForwardFailure=yes",
                "phone",
            ])
            .status();
        std::thread::sleep(Duration::from_secs(3));
    }
}

fn deploy() -> bool {
    let dir = home().join(".tailscale/phonekit");
    let ssh_config = home().join(".tailscale/ssh-phone-config");
    let ssh_arg = format!("ssh -F {}", ssh_config.display());
    let rsync_ok = Command::new("rsync")
        .args([
            "-av",
            "--delete",
            "--exclude",
            "target",
            "-e",
            &ssh_arg,
            &format!("{}/", dir.display()),
            "phone:phonekit/",
        ])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !rsync_ok {
        eprintln!("rsync failed");
        return false;
    }
    let remote = "cd ~/phonekit && cargo build 2>&1 | tail -1 && cp target/debug/phonekit ~/phonekit.new && mv -f ~/phonekit.new /data/data/com.termux/files/usr/bin/phonekit && export SVDIR=/data/data/com.termux/files/usr/var/service && sv restart phonekit-watch phonekit-serve";
    let ok = Command::new("ssh")
        .args(["-F", &ssh_config.to_string_lossy(), "phone", remote])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    println!("deployed (ok={ok})");
    ok
}

fn gates() -> bool {
    let mut all = true;
    let steps: [(&str, &[&str]); 3] = [
        ("fmt", &["fmt"]),
        ("test", &["test"]),
        ("clippy", &["clippy", "--", "-D", "warnings"]),
    ];
    for dir in [
        home().join(".tailscale/phonekit"),
        home().join(".tailscale/phonekit/mac"),
    ] {
        for (label, args) in steps {
            let ok = Command::new("cargo")
                .current_dir(&dir)
                .args(args)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            println!(
                "{} {}: {label}",
                if ok { "UP  " } else { "DOWN" },
                dir.display()
            );
            all &= ok;
        }
    }
    all
}

fn smoke() -> bool {
    let mut ok = doctor();
    let raw = run_output(
        "curl",
        &["-s", "-m", "15", "http://127.0.0.1:8399/status.json"],
    );
    match serde_json::from_str::<serde_json::Value>(&raw) {
        Ok(v) => println!(
            "status: {} battery={} driven_today={}",
            v["device_name"].as_str().unwrap_or("?"),
            v["battery"]["percentage"]
                .as_u64()
                .map(|n| n.to_string())
                .unwrap_or_else(|| "?".to_string()),
            v["today_miles"]
                .as_f64()
                .map(|n| format!("{n:.1}"))
                .unwrap_or_else(|| "?".to_string())
        ),
        Err(_) => {
            eprintln!("status.json parse failed");
            ok = false;
        }
    }
    let map = run_output("curl", &["-s", "-m", "10", "http://127.0.0.1:8399/map"]);
    ok &= check(
        "interactive map page",
        map.contains("Recenter on phone"),
        "/map",
    );
    println!(
        "{}",
        if ok {
            "SMOKE OK"
        } else {
            "SMOKE FAILURES (see above)"
        }
    );
    ok
}

fn conf_value(key: &str) -> String {
    let text = std::fs::read_to_string(home().join(".swiftbar/phonekit.conf")).unwrap_or_default();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == key {
                return v.trim().to_string();
            }
        }
    }
    String::new()
}

fn map_provider() -> String {
    conf_value("map_provider")
}

fn swiftbar() -> bool {
    let bin = home().join(".local/bin/phonekit-mac");
    let bin_s = bin.display().to_string();
    let health = run_output("curl", &["-s", "-m", "3", "http://127.0.0.1:8399/healthz"]);
    if health.trim() != "ok" {
        println!("🔴 phone");
        println!("---");
        println!("Phone page: DOWN");
        println!("Details (doctor) | bash={bin_s} param1=doctor terminal=true");
        println!(
            "Tunnel log (tail) | bash=/usr/bin/tail params=-20\\ {} terminal=true",
            home().join(".tailscale/tunnel.log").display()
        );
        return false;
    }
    let batt_raw = run_output(
        "curl",
        &["-s", "-m", "3", "http://127.0.0.1:8399/hook/battery"],
    );
    let batt: serde_json::Value =
        serde_json::from_str(&batt_raw).unwrap_or(serde_json::Value::Null);
    let pct = batt["percentage"]
        .as_u64()
        .map(|n| n.to_string())
        .unwrap_or_else(|| "?".to_string());
    let status = batt["status"].as_str().unwrap_or("?");
    println!("🟢 {pct}%");
    println!("---");
    println!("Phone page: UP ({status})");
    let loc_raw = run_output(
        "curl",
        &["-s", "-m", "3", "http://127.0.0.1:8399/location.json"],
    );
    if let Ok(loc) = serde_json::from_str::<serde_json::Value>(&loc_raw) {
        if let (Some(lat), Some(lon), Some(tst)) = (
            loc["lat"].as_f64(),
            loc["lon"].as_f64(),
            loc["time"].as_str().and_then(|s| s.parse::<u64>().ok()),
        ) {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::SystemTime::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let age = now.saturating_sub(tst);
            println!("Location: {lat}, {lon} ({age}s ago)");
            let provider = map_provider();
            if provider != "google" && provider != "none" {
                println!("Open map at phone (Apple) | href=https://maps.apple.com/?q={lat},{lon}");
            }
            if provider == "google" || provider == "both" {
                println!("Open map at phone (Google) | href=https://www.google.com/maps/search/?api=1&query={lat},{lon}");
            }
        }
    }
    println!("Open status page | href=http://localhost:8399/");
    println!("Open gallery | href=http://localhost:8399/gallery");
    println!("Re-check | bash={bin_s} param1=doctor terminal=false refresh=true");
    true
}

fn main() {
    let cmd = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "doctor".to_string());
    let ok = match cmd.as_str() {
        "doctor" => doctor(),
        "pregen" => pregen(),
        "status" => status(),
        "tunnel" => tunnel(),
        "deploy" => deploy(),
        "smoke" => smoke(),
        "check" => gates(),
        "swiftbar" => swiftbar(),
        _ => {
            eprintln!(
                "usage: phonekit-mac <doctor|pregen|status|tunnel|deploy|smoke|check|swiftbar>"
            );
            false
        }
    };
    std::process::exit(if ok { 0 } else { 1 });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_vector() {
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn extract_apikey_like_text() {
        assert_eq!(
            extract_between("<apikey>XYZ</apikey>", "<apikey>", "</apikey>").as_deref(),
            Some("XYZ")
        );
    }
}
