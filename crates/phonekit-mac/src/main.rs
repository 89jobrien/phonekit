use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

/// Location is stale when the newest fix is older than this. OwnTracks
/// normally republishes within minutes (and on every move); on
/// 2026-12-12 it replayed a cached 02:46 fix all day while the phone
/// drove elsewhere, and nothing flagged it. 1h is generous for a
/// moving phone and still catches a frozen fix the same day.
const MAX_LOCATION_AGE_SECS: u64 = 3600;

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

fn tailscale_socket() -> PathBuf {
    home().join(".tailscale/tailscaled.sock")
}

/// Base URL for the phone page plus whether it is the direct tailnet path.
/// Tailscale first: the phone binds its page on its tailnet IP, so the
/// local SSH tunnel (custom backup) is only used when that listener is
/// down.
fn phone_page_base() -> (String, bool) {
    let Some(ip) = phone_ip() else {
        return ("http://127.0.0.1:8399".to_string(), false);
    };
    let direct = format!("http://{ip}:8399");
    let health = run_output(
        "curl",
        &[
            "-s",
            "-m",
            "3",
            "--proxy",
            "socks5h://localhost:1055",
            &format!("{direct}/healthz"),
        ],
    );
    if health.trim() == "ok" {
        (direct, true)
    } else {
        ("http://127.0.0.1:8399".to_string(), false)
    }
}

/// GET a path from the phone page. The direct tailnet path needs the
/// userspace daemon's SOCKS proxy on this Mac (there is no TUN route);
/// the SSH-tunnel path is plain localhost.
fn phone_get(base: &str, direct: bool, path: &str, max_time: &str) -> String {
    let url = format!("{base}{path}");
    if direct {
        run_output(
            "curl",
            &[
                "-s",
                "-m",
                max_time,
                "--proxy",
                "socks5h://localhost:1055",
                &url,
            ],
        )
    } else {
        run_output("curl", &["-s", "-m", max_time, &url])
    }
}

/// Phone tailnet address from ~/.swiftbar/phonekit.conf (`phone_ip`).
/// No personal default is compiled into published source.
fn phone_ip() -> Option<String> {
    let v = conf_value("phone_ip");
    if v.is_empty() { None } else { Some(v) }
}

/// Whether the phone peer is online on the tailnet, via the local
/// tailscaled socket (`tailscale status --json`). Separates "phone
/// off the tailnet" from "phone online but Termux services down" —
/// with only the SSH tunnel to judge by, the two looked identical
/// (ambiguous SOCKS errors) for hours on 2026-12-12/13.
fn phone_peer_online() -> Option<bool> {
    let socket = tailscale_socket();
    let out = run_output(
        "tailscale",
        &[
            "--socket",
            &socket.display().to_string(),
            "status",
            "--json",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&out).ok()?;
    let ip = phone_ip()?;
    v["Peer"].as_object()?.values().find(|p| {
        p["TailscaleIPs"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(ip.as_str())))
    })?["Online"]
        .as_bool()
}

fn doctor() -> bool {
    let mut all = true;
    let ts = !run_output("pgrep", &["-f", "tailscaled --tun=userspace"])
        .trim()
        .is_empty();
    all &= check("tailscaled userspace daemon", ts, "pgrep");
    match phone_peer_online() {
        Some(true) => all &= check("phone tailnet peer", true, "online"),
        Some(false) => all &= check("phone tailnet peer", false, "offline"),
        None => {
            all &= check(
                "phone tailnet peer",
                false,
                "unknown (tailscale status failed)",
            )
        }
    }
    // Tailscale direct path first; the SSH tunnel is only judged when
    // the direct path is down (it is the backup, not the default).
    let (phone_base, direct_ok) = phone_page_base();
    all &= check("phone page (tailscale direct)", direct_ok, &phone_base);
    if !direct_ok {
        let sup = !run_output("pgrep", &["-f", "tailscale/tunnel.sh"])
            .trim()
            .is_empty()
            || !run_output("pgrep", &["-f", "phonekit-mac tunnel"])
                .trim()
                .is_empty();
        all &= check("tunnel supervisor (backup)", sup, "phonekit-mac tunnel");
        let listener = "127.0.0.1:8399"
            .to_socket_addrs()
            .ok()
            .and_then(|mut a| a.next())
            .map(|addr| TcpStream::connect_timeout(&addr, Duration::from_secs(2)).is_ok())
            .unwrap_or(false);
        all &= check("tunnel listener :8399 (backup)", listener, "localhost:8399");
    }
    let ingest_up = "127.0.0.1:8401"
        .to_socket_addrs()
        .ok()
        .and_then(|mut a| a.next())
        .map(|addr| TcpStream::connect_timeout(&addr, Duration::from_secs(2)).is_ok())
        .unwrap_or(false);
    all &= check(
        "mac ingest :8401 (Tier-2 receiver)",
        ingest_up,
        "localhost:8401",
    );
    let health = phone_get(&phone_base, direct_ok, "/healthz", "5");
    all &= check("phone page healthz", health.trim() == "ok", &phone_base);
    let status_raw = phone_get(&phone_base, direct_ok, "/status.json", "5");
    let status_val: Option<serde_json::Value> = serde_json::from_str(&status_raw).ok();
    let device = status_val
        .as_ref()
        .and_then(|v| v["device_name"].as_str().map(|s| s.to_string()));
    all &= check(
        "phone status.json",
        device.is_some(),
        device.as_deref().unwrap_or("no response"),
    );
    let loc_age = status_val
        .as_ref()
        .and_then(|v| v["location_age_secs"].as_u64());
    let loc_fresh = matches!(loc_age, Some(a) if a <= MAX_LOCATION_AGE_SECS);
    let loc_detail = match loc_age {
        Some(age) if age <= MAX_LOCATION_AGE_SECS => format!("{age}s ago"),
        Some(age) => {
            let coords = status_val
                .as_ref()
                .and_then(|v| {
                    let loc = &v["location"];
                    Some(format!("{},{}", loc["lat"].as_f64()?, loc["lon"].as_f64()?))
                })
                .unwrap_or_else(|| "?".to_string());
            format!("STALE {age}s ago ({coords})")
        }
        None => "no location".to_string(),
    };
    all &= check("location fresh", loc_fresh, &loc_detail);
    let plugin = home().join(".swiftbar/plugins/phonekit.30s.sh");
    all &= check("swiftbar plugin", plugin.exists(), "installed");
    let cron = run_output("crontab", &["-l"]);
    let cron_ok = cron.contains("pregen-thumbs.sh") || cron.contains("phonekit-mac pregen");
    all &= check("pregen cron", cron_ok, "crontab");
    let syncthing_ok = (|| -> Option<bool> {
        let cfgtext =
            std::fs::read_to_string(home().join(".tailscale/syncthing/config.xml")).ok()?;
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
    let dotfiles_state = (|| -> Option<bool> {
        let out = ssh_phone_output("phonekit dotfiles status --json");
        let v: serde_json::Value = serde_json::from_str(&out).ok()?;
        v["ok"].as_bool()
    })();
    let dotfiles_detail = match dotfiles_state {
        Some(true) => "in sync",
        Some(false) => "drift (run phonekit-mac provision)",
        None => "unavailable (phonekit missing? run provision)",
    };
    all &= check(
        "phone dotfiles",
        dotfiles_state == Some(true),
        dotfiles_detail,
    );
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
    let mirror = home().join(".tailscale/data/phone-photos");
    let cache = home().join(".tailscale/cache/thumb-cache");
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
    let ssh_config = home().join(".tailscale/config/ssh-phone-config");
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
    let (base, direct) = phone_page_base();
    let raw = phone_get(&base, direct, "/status.json", "10");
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
    let ssh_config = home().join(".tailscale/config/ssh-phone-config");
    loop {
        // Tailscale first: while the phone's page is reachable directly
        // over the tailnet, the SSH tunnel is not started at all.
        if phone_page_base().1 {
            std::thread::sleep(Duration::from_secs(30));
            continue;
        }
        let Some(phone_ip) = phone_ip() else {
            eprintln!("phonekit-mac tunnel: phone_ip is not set in ~/.swiftbar/phonekit.conf");
            std::thread::sleep(Duration::from_secs(30));
            continue;
        };
        let phone_port = conf_value("phone_port");
        let spec = format!(
            "8399:{phone_ip}:{}",
            if phone_port.is_empty() {
                "8399"
            } else {
                &phone_port
            }
        );
        // Ride the tailnet via `tailscale nc` instead of the SOCKS
        // ProxyCommand in ssh-phone-config: on this Mac tailscaled
        // runs userspace-networking, and `tailscale nc` failures say
        // exactly what is wrong (refused vs timeout vs peer offline)
        // where SOCKS `nc` only ever said "SOCKS error 1".
        let proxy = format!(
            "ProxyCommand=tailscale --socket={} nc %h %p",
            tailscale_socket().display()
        );
        let _ = Command::new("ssh")
            .args([
                "-F",
                &ssh_config.to_string_lossy(),
                "-N",
                "-L",
                &spec,
                "-o",
                &proxy,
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

/// One-liner install: cross-compile on the Mac (the on-phone rustc build
/// is broken, see AGENTS.md), push the binary into `$PREFIX/bin`, then
/// `phonekit up` (wake-lock, sv up, healthz verify). The units are
/// stopped first: Android refuses to overwrite a running executable.
fn deploy() -> bool {
    let Some(artefact) = cross_compile_phonekit() else {
        return false;
    };
    let ssh_config = ssh_phone_config();
    let ssh_arg = format!("ssh -F {}", ssh_config.display());
    let remote = |cmd: &str| {
        Command::new("ssh")
            .args(["-F", &ssh_config.to_string_lossy(), "phone", cmd])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    };
    let _ = remote("export SVDIR=$PREFIX/var/service; sv down phonekit-watch phonekit-serve");
    let push_ok = Command::new("rsync")
        .args([
            "-av",
            "-e",
            &ssh_arg,
            &artefact.display().to_string(),
            "phone:/data/data/com.termux/files/usr/bin/phonekit",
        ])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let up_ok = push_ok && remote("chmod +x $PREFIX/bin/phonekit && phonekit up");
    println!("deployed (ok={up_ok})");
    up_ok
}

fn ssh_phone_config() -> PathBuf {
    home().join(".tailscale/config/ssh-phone-config")
}

fn ssh_phone_output(remote: &str) -> String {
    run_output(
        "ssh",
        &[
            "-F",
            &ssh_phone_config().display().to_string(),
            "phone",
            remote,
        ],
    )
}

fn ssh_phone(remote: &str) -> bool {
    Command::new("ssh")
        .args([
            "-F",
            &ssh_phone_config().display().to_string(),
            "phone",
            remote,
        ])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Find `<ndk>/toolchains/llvm/prebuilt/<host>/bin/aarch64-linux-android24-clang`
/// under any of `roots` (an NDK dir, an SDK `ndk/` dir, or an SDK root).
/// Deterministic: roots in order, directory walk sorted by file name.
fn find_ndk_clang_in(roots: &[PathBuf]) -> Option<PathBuf> {
    fn walk(dir: &std::path::Path, depth: u32) -> Option<PathBuf> {
        if depth == 0 {
            return None;
        }
        let mut entries: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let path = e.path();
            if path.is_dir() {
                if let Some(found) = walk(&path, depth - 1) {
                    return Some(found);
                }
            } else if e.file_name() == "aarch64-linux-android24-clang" {
                return Some(path);
            }
        }
        None
    }
    roots.iter().find_map(|r| walk(r, 8))
}

/// NDK clang search roots: `$ANDROID_NDK_HOME`, `$ANDROID_HOME/ndk`,
/// default SDK locations on macOS/Linux.
fn android_ndk_clang() -> Option<PathBuf> {
    let mut roots = Vec::new();
    if let Some(v) = std::env::var_os("ANDROID_NDK_HOME") {
        roots.push(PathBuf::from(v));
    }
    if let Some(v) = std::env::var_os("ANDROID_HOME") {
        let sdk = PathBuf::from(v);
        roots.push(sdk.join("ndk"));
        roots.push(sdk);
    }
    roots.push(home().join("Library/Android/sdk/ndk"));
    roots.push(home().join("Library/Android/sdk"));
    roots.push(home().join("Android/Sdk/ndk"));
    find_ndk_clang_in(&roots)
}

/// Cross-compile the phone binary on the Mac with the NDK clang linker
/// (on-phone rustc builds are broken, see AGENTS.md). Returns the
/// release artefact path; prints the reason on failure.
fn cross_compile_phonekit() -> Option<PathBuf> {
    let clang = android_ndk_clang().or_else(|| {
        eprintln!(
            "Android NDK clang not found (install NDK r26+ under \
             ~/Library/Android/sdk/ndk or set ANDROID_NDK_HOME)"
        );
        None
    })?;
    let phonekit_src = home().join("dev/phonekit");
    let mut build = Command::new("cargo");
    build
        .current_dir(&phonekit_src)
        .args([
            "build",
            "--release",
            "--target",
            "aarch64-linux-android",
            "-p",
            "phonekit",
        ])
        .env("CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER", &clang)
        .env("CC_aarch64_linux_android", &clang);
    let ar = clang.with_file_name("llvm-ar");
    if ar.is_file() {
        build.env("AR_aarch64_linux_android", &ar);
    }
    let build_ok = build.status().map(|s| s.success()).unwrap_or(false);
    let artefact = phonekit_src.join("target/aarch64-linux-android/release/phonekit");
    if !build_ok || !artefact.is_file() {
        eprintln!("cross-compile failed (rustup target add aarch64-linux-android?)");
        return None;
    }
    Some(artefact)
}

/// Pure provision plan rendering (dry-run + unit-tested shape).
fn provision_plan_lines(dotfiles: &std::path::Path, has_secrets: bool) -> Vec<String> {
    let ssh_arg = format!("ssh -F {}", ssh_phone_config().display());
    let mut lines = vec![
        "cargo build --release --target aarch64-linux-android -p phonekit (Mac cross-compile; NDK clang linker)"
            .to_string(),
        format!("rsync -av -e '{ssh_arg}' <cross-artefact> phone:phone-dotfiles/phonekit-bin"),
        format!(
            "rsync -av --exclude .git -e '{ssh_arg}' {}/ phone:phone-dotfiles/",
            dotfiles.display()
        ),
    ];
    if has_secrets {
        lines.push(
            "age -d -i ~/.config/phonekit/age.key secrets.age -> stage 0700 tempdir".to_string(),
        );
        lines.push(format!(
            "rsync -av -e '{ssh_arg}' <stage>/home/.ssh/ phone:.ssh/ && \
             rsync -av -e '{ssh_arg}' <stage>/home/.cargo/ phone:.cargo/ && \
             rsync -av -e '{ssh_arg}' <stage>/prefix/etc/ssh/ \
             phone:/data/data/com.termux/files/usr/etc/ssh/"
        ));
        lines.push("ensure phone pubkey in ~/.ssh/authorized_keys; shred stage".to_string());
    }
    lines.push("ssh phone 'sh ~/phone-dotfiles/bootstrap.sh'".to_string());
    lines.push("ssh phone 'phonekit bootstrap'".to_string());
    lines.push("phonekit-mac doctor".to_string());
    lines
}

/// Append `pubkey_line` to the authorized_keys file at `path` if absent.
fn ensure_authorized_key_at(path: &std::path::Path, pubkey_line: &str) -> bool {
    let line = pubkey_line.trim();
    if line.is_empty() {
        return false;
    }
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    if existing.lines().any(|l| l.trim() == line) {
        return true;
    }
    if path
        .parent()
        .is_some_and(|parent| std::fs::create_dir_all(parent).is_err())
    {
        return false;
    }
    let mut text = existing;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(line);
    text.push('\n');
    if std::fs::write(path, text).is_err() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    true
}

fn ensure_authorized_key(pubkey_line: &str) -> bool {
    ensure_authorized_key_at(&home().join(".ssh/authorized_keys"), pubkey_line)
}

/// Best-effort overwrite-then-remove of every file under `dir`.
fn shred_dir(dir: &std::path::Path) {
    fn walk(p: &std::path::Path) {
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                let path = e.path();
                if path.is_dir() {
                    walk(&path);
                } else if let Ok(meta) = std::fs::metadata(&path) {
                    let zeros = vec![0u8; meta.len() as usize];
                    let _ = std::fs::write(&path, zeros);
                }
            }
        }
    }
    walk(dir);
    let _ = std::fs::remove_dir_all(dir);
}

/// Mac-driven primary restore: push the dotfiles checkout, decrypt and
/// push secrets (dual-recipient bundle; Mac escrow key), run remote
/// bootstrap, verify with doctor. `--dry-run` prints the plan only.
fn provision(dotfiles_arg: Option<&str>, dry_run: bool) -> bool {
    let dir = dotfiles_arg
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join("dev/phone-dotfiles"));
    let manifest =
        phonekit_infra::dotfiles::Dotfiles::new(dir.clone(), home(), dir.clone()).load_manifest();
    let manifest = match manifest {
        Ok(m) => m,
        Err(e) => {
            eprintln!(
                "provision: cannot load {}: {e}",
                dir.join("manifest.toml").display()
            );
            return false;
        }
    };
    let has_secrets = manifest
        .secrets
        .as_ref()
        .map(|s| !s.bundle.is_empty() && dir.join(&s.bundle).is_file())
        .unwrap_or(false);
    let lines = provision_plan_lines(&dir, has_secrets);
    if dry_run {
        for l in &lines {
            println!("dry-run: {l}");
        }
        return true;
    }
    if phone_peer_online() != Some(true) {
        eprintln!("provision: phone peer not online on the tailnet");
        return false;
    }
    if !ssh_phone("true") {
        eprintln!(
            "provision: ssh phone failed — finish phase 0 (openssh + Mac pubkey in \
             ~/.ssh/authorized_keys on the phone; see phone-dotfiles README)"
        );
        return false;
    }
    let ssh_arg = format!("ssh -F {}", ssh_phone_config().display());
    // Cross-compile on the Mac: on-phone rustc build is broken with
    // Termux rustc 1.100.1 (see AGENTS.md). Fail before touching the phone.
    let Some(artefact) = cross_compile_phonekit() else {
        return false;
    };
    let rsync_ok = Command::new("rsync")
        .args([
            "-av",
            "--exclude",
            ".git",
            "-e",
            &ssh_arg,
            &format!("{}/", dir.display()),
            "phone:phone-dotfiles/",
        ])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !rsync_ok {
        eprintln!("provision: rsync of dotfiles failed");
        return false;
    }
    let bin_ok = Command::new("rsync")
        .args([
            "-av",
            "-e",
            &ssh_arg,
            &artefact.display().to_string(),
            "phone:phone-dotfiles/phonekit-bin",
        ])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !bin_ok {
        eprintln!("provision: binary artefact push failed");
        return false;
    }
    if has_secrets {
        let bundle_rel = manifest
            .secrets
            .as_ref()
            .map(|s| s.bundle.clone())
            .unwrap_or_default();
        let age_key = std::env::var_os("PHONEKIT_AGE_KEY")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join(".config/phonekit/age.key"));
        if !age_key.is_file() {
            eprintln!(
                "provision: escrow age key missing at {} (generate: age-keygen -o ~/.config/phonekit/age.key; commit only the .pub)",
                age_key.display()
            );
            return false;
        }
        let stage = std::env::temp_dir().join(format!("phonekit-provision-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&stage);
        if std::fs::create_dir_all(stage.join("home/.ssh")).is_err() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(&stage, std::fs::Permissions::from_mode(0o700));
        }
        let tar_path = stage.join("bundle.tar");
        let decrypt_ok = Command::new("age")
            .args(["-d", "-i"])
            .arg(&age_key)
            .arg("-o")
            .arg(&tar_path)
            .arg(dir.join(&bundle_rel))
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        let extract_ok = decrypt_ok
            && Command::new("tar")
                .args(["-xf"])
                .arg(&tar_path)
                .arg("-C")
                .arg(&stage)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
        if !extract_ok {
            eprintln!("provision: secrets decrypt/extract failed (age + tar required)");
            shred_dir(&stage);
            return false;
        }
        let push = |local: &str, remote: &str| {
            if !std::path::Path::new(local).is_dir() {
                // Nothing staged for this target (e.g. no cargo credentials).
                return true;
            }
            Command::new("rsync")
                .args(["-av", "-e", &ssh_arg, local, remote])
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        };
        let ssh_stage = stage.join("home/.ssh/");
        let cargo_stage = stage.join("home/.cargo/");
        let host_stage = stage.join("prefix/etc/ssh/");
        let pushed = push(&ssh_stage.display().to_string(), "phone:.ssh/")
            && push(&cargo_stage.display().to_string(), "phone:.cargo/")
            && push(
                &host_stage.display().to_string(),
                "phone:/data/data/com.termux/files/usr/etc/ssh/",
            );
        let pubkey =
            std::fs::read_to_string(stage.join("home/.ssh/id_ed25519.pub")).unwrap_or_default();
        // No phone client key yet (fresh install): nothing to trust on the Mac.
        let key_ok = pubkey.trim().is_empty() || ensure_authorized_key(pubkey.trim());
        shred_dir(&stage);
        if !pushed || !key_ok {
            eprintln!("provision: secrets push or authorized_keys update failed");
            return false;
        }
    }
    if !ssh_phone("sh ~/phone-dotfiles/bootstrap.sh") {
        eprintln!("provision: remote bootstrap.sh failed");
        return false;
    }
    if !ssh_phone("phonekit bootstrap") {
        eprintln!("provision: remote phonekit bootstrap failed");
        return false;
    }
    doctor()
}

fn gates() -> bool {
    let mut all = true;
    // Workspace gate: the root manifest is a virtual workspace, so
    // one run per step covers phonekit + domain + infra + mac.
    let steps: [(&str, &[&str]); 3] = [
        ("fmt", &["fmt", "--all"]),
        ("test", &["test", "--workspace"]),
        (
            "clippy",
            &[
                "clippy",
                "--workspace",
                "--all-targets",
                "--",
                "-D",
                "warnings",
            ],
        ),
    ];
    for dir in [home().join("dev/phonekit")] {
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
    let (base, direct) = phone_page_base();
    let raw = phone_get(&base, direct, "/status.json", "15");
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
    let map = phone_get(&base, direct, "/map", "10");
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
        match line.split_once('=') {
            Some((k, v)) if k.trim() == key => return v.trim().to_string(),
            _ => {}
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
    let (base, direct) = phone_page_base();
    let health = phone_get(&base, direct, "/healthz", "3");
    if health.trim() != "ok" {
        println!("🔴 phone");
        println!("---");
        println!("Phone page: DOWN");
        println!("Details (doctor) | bash={bin_s} param1=doctor terminal=true");
        println!(
            "Tunnel log (tail) | bash=/usr/bin/tail params=-20\\ {} terminal=true",
            home().join(".tailscale/logs/tunnel.log").display()
        );
        return false;
    }
    let batt_raw = phone_get(&base, direct, "/hook/battery", "3");
    let batt: serde_json::Value =
        serde_json::from_str(&batt_raw).unwrap_or(serde_json::Value::Null);
    let pct = batt["percentage"]
        .as_u64()
        .map(|n| n.to_string())
        .unwrap_or_else(|| "?".to_string());
    let status = batt["status"].as_str().unwrap_or("?");
    let loc_raw = phone_get(&base, direct, "/location.json", "3");
    let loc_val: Option<serde_json::Value> = serde_json::from_str(&loc_raw).ok();
    let loc_age = loc_val
        .as_ref()
        .and_then(|v| v["time"].as_str().and_then(|s| s.parse::<u64>().ok()))
        .map(|tst| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::SystemTime::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            now.saturating_sub(tst)
        });
    let stale = !matches!(loc_age, Some(a) if a <= MAX_LOCATION_AGE_SECS);
    println!(
        "{} {pct}%{}",
        if stale { "🟡" } else { "🟢" },
        if stale { " stale GPS" } else { "" }
    );
    println!("---");
    println!("Phone page: UP ({status})");
    if let Some(loc) = &loc_val
        && let (Some(lat), Some(lon)) = (loc["lat"].as_f64(), loc["lon"].as_f64())
    {
        let age = loc_age.unwrap_or(0);
        println!(
            "Location: {}{lat}, {lon} ({age}s ago)",
            if stale { "STALE " } else { "" }
        );
        let provider = map_provider();
        if provider != "google" && provider != "none" {
            println!("Open map at phone (Apple) | href=https://maps.apple.com/?q={lat},{lon}");
        }
        if provider == "google" || provider == "both" {
            println!(
                "Open map at phone (Google) | href=https://www.google.com/maps/search/?api=1&query={lat},{lon}"
            );
        }
    }
    println!("Open status page | href=http://localhost:8399/");
    println!("Open gallery | href=http://localhost:8399/gallery");
    println!("Re-check | bash={bin_s} param1=doctor terminal=false refresh=true");
    true
}

// --- Tier-2 ingest receiver (2026-12-13): OwnTracks posts directly
// to the Mac over the tailnet (`tailscale serve` forwards
// tailnet-IP:8401 -> 127.0.0.1:8401), and GPS Logger GPX files arrive
// via Syncthing into ~/.tailscale/data/gps-logger. Neither path
// depends on Termux staying alive on the phone — when Samsung kills
// the Termux uid, GPS coords and tracking keep flowing here, and the
// mirror page below keeps serving last-known state. Store mirrors
// the phone-side file formats under ~/.tailscale/phonekit-mac/ so
// fixes are interchangeable with phonekit-infra's readers.
const INGEST_PORT: u16 = 8401;

fn ingest_dir() -> PathBuf {
    home().join(".tailscale/phonekit-mac")
}

fn fix_from_value(v: &serde_json::Value) -> Option<phonekit_domain::LocationFix> {
    let lat = v["lat"].as_f64()?;
    let lon = v["lon"].as_f64()?;
    let tst = v["tst"].as_u64().or_else(|| {
        v["time"]
            .as_str()
            .and_then(|s| s.trim().parse::<u64>().ok())
    });
    Some(phonekit_domain::LocationFix {
        lat,
        lon,
        time: tst.map(|t| t.to_string()).unwrap_or_default(),
        tst_epoch: tst,
        speed_mps: v["vel"].as_f64(),
        course_deg: v["cog"].as_f64(),
    })
}

/// Canonical Mac store: the single-writer SQLite database
/// (`phonekit.db`) shared schema with the phone outbox.
fn mac_store() -> Option<phonekit_infra::location_store::LocationStore> {
    phonekit_infra::location_store::LocationStore::open(&ingest_dir().join("phonekit.db")).ok()
}

fn collect_gpx(dir: &PathBuf, depth: u32, out: &mut Vec<(SystemTime, PathBuf)>) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_gpx(&path, depth - 1, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("gpx"))
            .unwrap_or(false)
            && let Ok(meta) = std::fs::metadata(&path)
            && let Ok(modified) = meta.modified()
        {
            out.push((modified, path));
        }
    }
}

/// Newest GPX fix from the Syncthing-delivered GPS Logger folder.
fn mac_gpx_fix() -> Option<phonekit_domain::LocationFix> {
    let root = home().join(".tailscale/data/gps-logger");
    let mut files = Vec::new();
    collect_gpx(&root, 3, &mut files);
    files.sort_by_key(|(t, _)| *t);
    let (_, file) = files.pop()?;
    let mut f = std::fs::File::open(&file).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(65_536))).ok()?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).ok()?;
    let tail = String::from_utf8_lossy(&bytes);
    phonekit_domain::parse_last_gpx_point(&tail)
}

/// Folds the newest GPX fix into the store (idempotent by natural
/// key) so queries see one table regardless of source.
fn sync_gpx_into_store(store: &phonekit_infra::location_store::LocationStore) {
    if let Some(fix) = mac_gpx_fix()
        && let Some(rec) = phonekit_domain::location_record::LocationRecord::from_fix(
            &fix,
            phonekit_domain::location_record::LocationSource::Gpx,
            "phone",
        )
    {
        let _ = store.insert(&rec, true);
    }
}

fn mac_latest_location() -> Option<phonekit_domain::LocationFix> {
    let store = mac_store()?;
    sync_gpx_into_store(&store);
    store.latest().ok().flatten().map(|r| r.to_fix())
}

fn mac_device_name() -> String {
    let name = run_output("scutil", &["--get", "ComputerName"])
        .trim()
        .to_string();
    if name.is_empty() {
        "mac".to_string()
    } else {
        name
    }
}

/// Parses CoreLocationCLI `--json` output into a fix. Every number is
/// encoded as a string ("latitude":"32.625869") and speed/direction use
/// -1 sentinels when unknown. Coordinates must NOT be filtered for sign
/// (longitude is negative in the western hemisphere); only the optional
/// motion fields drop their sentinel. `time` ("2026-12-14 17:02:56
/// +0000") is parsed to an epoch when possible, else now is used.
fn core_json_fix(json: &str) -> Option<phonekit_domain::LocationFix> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let num = |k: &str| {
        v[k].as_f64()
            .or_else(|| v[k].as_str().and_then(|s| s.trim().parse().ok()))
    };
    let motion = |k: &str| num(k).filter(|n: &f64| *n >= 0.0);
    let lat = num("latitude")?;
    let lon = num("longitude")?;
    let tst = v["time"]
        .as_str()
        .and_then(phonekit_domain::parse_iso8601_epoch)
        .unwrap_or_else(now_epoch);
    Some(phonekit_domain::LocationFix {
        lat,
        lon,
        time: tst.to_string(),
        tst_epoch: Some(tst),
        speed_mps: motion("speed"),
        course_deg: motion("direction"),
    })
}

fn core_location_fix() -> Option<phonekit_domain::LocationFix> {
    core_json_fix(&run_output("CoreLocationCLI", &["--json"]))
}

fn ip_location_fix() -> Option<phonekit_domain::LocationFix> {
    let ip_json = run_output("curl", &["-s", "-m", "8", "https://ipinfo.io/json"]);
    let v: serde_json::Value = serde_json::from_str(&ip_json).ok()?;
    let (lat, lon) = v["loc"].as_str()?.split_once(',')?;
    let tst = now_epoch();
    Some(phonekit_domain::LocationFix {
        lat: lat.parse().ok()?,
        lon: lon.parse().ok()?,
        time: tst.to_string(),
        tst_epoch: Some(tst),
        speed_mps: None,
        course_deg: None,
    })
}

/// The Mac's own location for interactive use: CoreLocation
/// (accurate, permission-gated, Wi-Fi-assisted on a laptop) first,
/// city-level IP geolocation as an always-available fallback.
fn mac_own_location() -> Option<(
    phonekit_domain::LocationFix,
    phonekit_domain::location_record::LocationSource,
)> {
    use phonekit_domain::location_record::LocationSource;
    core_location_fix()
        .map(|f| (f, LocationSource::CoreLocation))
        .or_else(|| ip_location_fix().map(|f| (f, LocationSource::IpGeo)))
}

/// CoreLocation fix dropped by the `com.phonekit.mac-corelocation`
/// LaunchAgent (`mac-corelocation.json`). TCC attributes location to
/// the nearest responsible process: when phonekit-mac spawns the helper
/// the request is denied, but when launchd runs the helper directly it
/// succeeds (verified 2026-12-14). Only fresh fixes (<= 15 min) count.
fn dropped_core_location_fix() -> Option<phonekit_domain::LocationFix> {
    let text = std::fs::read_to_string(ingest_dir().join("mac-corelocation.json")).ok()?;
    let fix = core_json_fix(&text)?;
    let tst = fix.tst_epoch?;
    if now_epoch().saturating_sub(tst) > 900 {
        return None;
    }
    Some(fix)
}

fn record_fix(
    store: &phonekit_infra::location_store::LocationStore,
    fix: &phonekit_domain::LocationFix,
    source: phonekit_domain::location_record::LocationSource,
) -> bool {
    use phonekit_domain::location_record::LocationRecord;
    let Some(rec) = LocationRecord::from_fix(fix, source, &mac_device_name()) else {
        return false;
    };
    store.insert(&rec, true).unwrap_or(false)
}

/// Background tracker: CoreLocation only (from the drop file), no IP
/// fallback. City-level ipgeo rows are useless as a track and excluded
/// from trips anyway; storing them just polluted history.
fn record_mac_location(store: &phonekit_infra::location_store::LocationStore) -> bool {
    match dropped_core_location_fix() {
        Some(fix) => record_fix(
            store,
            &fix,
            phonekit_domain::location_record::LocationSource::CoreLocation,
        ),
        None => false,
    }
}

fn locate() -> bool {
    let Some(store) = mac_store() else {
        eprintln!("store unavailable");
        return false;
    };
    match mac_own_location() {
        Some((fix, source)) => {
            let inserted = record_fix(&store, &fix, source);
            println!(
                "{} source={} {}",
                phonekit_domain::render_location_json(&fix),
                source.as_str(),
                if inserted { "stored" } else { "already stored" }
            );
            true
        }
        None => {
            eprintln!(
                "no location: grant Location Services to CoreLocationCLI (System Settings > Privacy & Security) or check network"
            );
            false
        }
    }
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Mirror report from Mac-known data only. Battery/disk/services are
/// phone-local (Termux probes) and stay null here — the phone page
/// via tunnel remains source of truth while Termux is alive; this
/// mirror is what keeps coords/discharge history visible when it
/// isn't.
fn mirror_report() -> phonekit_domain::StatusReport {
    let location = mac_latest_location();
    let now = now_epoch();
    let location_age_secs = location
        .as_ref()
        .and_then(|f| f.tst_epoch)
        .map(|t| now.saturating_sub(t));
    let (today_miles, total_miles) = mac_store()
        .and_then(|store| store.all().ok())
        .map(|records| phonekit_domain::location_record::trip_miles_records(&records, now))
        .unwrap_or((0.0, 0.0));
    let driving_label = location
        .as_ref()
        .and_then(|f| phonekit_domain::driving_label(f, location_age_secs));
    let device_name = mirror_device_name();
    phonekit_domain::StatusReport {
        battery: None,
        disk_use_pct: None,
        uptime_secs: 0,
        generated_at: run_output("date", &["+%Y-%m-%dT%H:%M:%S%z"])
            .trim()
            .to_string(),
        services: Vec::new(),
        syncthing: None,
        thumb_cache_files: mac_thumb_cache_count(),
        tile_packs: Vec::new(),
        device_name,
        location,
        location_age_secs,
        notes: mac_notes(),
        battery_tail: Vec::new(),
        today_miles,
        total_miles,
        driving_label,
        audit_tail: mac_audit_tail(),
        battery_levels: Vec::new(),
        page_refresh_secs: None,
    }
}

fn ingest_respond(stream: &mut TcpStream, code: u16, text: &str, content_type: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {code} {text}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
}

fn ingest_respond_bytes(
    stream: &mut TcpStream,
    code: u16,
    text: &str,
    content_type: &str,
    body: &[u8],
) {
    let header = format!(
        "HTTP/1.1 {code} {text}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
}

fn fmt_epoch_local(epoch: u64) -> String {
    run_output("date", &["-r", &epoch.to_string(), "+%Y-%m-%d %H:%M:%S %Z"])
        .trim()
        .to_string()
}

fn parse_tile_path(path: &str) -> Option<(u32, u32, u32)> {
    let mut parts = path.trim_start_matches('/').split('/');
    if parts.next()? != "tile" {
        return None;
    }
    let z: u32 = parts.next()?.parse().ok()?;
    let x: u32 = parts.next()?.parse().ok()?;
    let y: u32 = parts.next()?.strip_suffix(".png")?.parse().ok()?;
    if parts.next().is_some() || !phonekit_domain::valid_tile(z, x, y) {
        return None;
    }
    Some((z, x, y))
}

/// Map tile bytes for the mirror map: disk cache under the ingest
/// dir, else fetch from OpenStreetMap (Mac egress) and cache — same
/// source the phone uses, so browsers never leave the tailnet.
fn tile_bytes(z: u32, x: u32, y: u32) -> Option<Vec<u8>> {
    let cache_dir = ingest_dir().join("tile-cache");
    std::fs::create_dir_all(&cache_dir).ok()?;
    let cache_path = cache_dir.join(format!("{z}_{x}_{y}.png"));
    if let Ok(bytes) = std::fs::read(&cache_path) {
        return Some(bytes);
    }
    if !phonekit_infra::read_config().tile_fetch_enabled {
        return None;
    }
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = cache_dir.join(format!("{z}_{x}_{y}.{nanos}.tmp"));
    let url = format!("https://tile.openstreetmap.org/{z}/{x}/{y}.png");
    let status = Command::new("curl")
        .args([
            "-s",
            "-m",
            "15",
            "-A",
            "phonekit-mac/0.1 (personal tailnet mirror)",
            "-o",
            &tmp_path.to_string_lossy(),
            &url,
        ])
        .status()
        .ok()?;
    if !status.success() {
        let _ = std::fs::remove_file(&tmp_path);
        return None;
    }
    std::fs::rename(&tmp_path, &cache_path).ok()?;
    std::fs::read(&cache_path).ok()
}

fn handle_tile(stream: &mut TcpStream, path: &str) {
    let bytes = parse_tile_path(path).and_then(|(z, x, y)| tile_bytes(z, x, y));
    match bytes {
        Some(b) => ingest_respond_bytes(stream, 200, "OK", "image/png", &b),
        None => ingest_respond(stream, 404, "Not Found", "text/plain", "tile unavailable"),
    }
}

/// Isolated location page on the mirror: newest fix across sources
/// with a map, per-source timestamps, raw OwnTracks fields, trip
/// miles, and recent history. Kept separate from the status mirror
/// so coords/GPS health can be eyeballed (and bookmarked) alone.
fn location_page_html() -> String {
    use phonekit_domain::location_record::LocationSource;
    let now = now_epoch();
    let store = mac_store();
    if let Some(s) = &store {
        sync_gpx_into_store(s);
    }
    let by_source = |src: LocationSource| {
        store
            .as_ref()
            .and_then(|s| s.latest_by_source(src).ok().flatten())
    };
    let own_rec = by_source(LocationSource::OwnTracks);
    let gpx_rec = by_source(LocationSource::Gpx);
    let mac_rec =
        by_source(LocationSource::CoreLocation).or_else(|| by_source(LocationSource::IpGeo));
    let own = own_rec.as_ref().map(|r| r.to_fix());
    let gpx = gpx_rec.as_ref().map(|r| r.to_fix());
    let mac_own = mac_rec.as_ref().map(|r| r.to_fix());
    let latest = store
        .as_ref()
        .and_then(|s| s.latest().ok().flatten())
        .map(|r| r.to_fix());
    let source_row = |label: &str, fix: &Option<phonekit_domain::LocationFix>| match fix {
        Some(f) => {
            let when = match f.tst_epoch {
                Some(t) => format!(
                    "{} ({})",
                    fmt_epoch_local(t),
                    phonekit_domain::format_age(now.saturating_sub(t))
                ),
                None => phonekit_domain::escape_html(&f.time),
            };
            format!("<li>{label}: {}, {} — {when}</li>", f.lat, f.lon)
        }
        None => format!("<li>{label}: <em>none yet</em></li>"),
    };
    let current = match &latest {
        Some(fix) => {
            let age_secs = fix.tst_epoch.map(|t| now.saturating_sub(t));
            let stale = !matches!(age_secs, Some(a) if a <= MAX_LOCATION_AGE_SECS);
            let when = match fix.tst_epoch {
                Some(t) => format!(
                    "{} ({})",
                    fmt_epoch_local(t),
                    phonekit_domain::format_age(now.saturating_sub(t))
                ),
                None => phonekit_domain::escape_html(&fix.time),
            };
            let banner = if stale {
                format!(
                    "<p><strong>STALE — newest fix {}; phone may be off / between updates.</strong></p>",
                    age_secs
                        .map(phonekit_domain::format_age)
                        .unwrap_or_else(|| "unknown".to_string())
                )
            } else {
                String::new()
            };
            format!(
                "{banner}<p>Latest: <strong>{}, {}</strong> ({when})</p>\
                 <p><a href=\"https://maps.apple.com/?q={0:.6},{1:.6}\">Apple Maps</a> · \
                 <a href=\"https://www.google.com/maps/search/?api=1&query={0:.6},{1:.6}\">Google Maps</a></p>{2}",
                fix.lat,
                fix.lon,
                phonekit_domain::render_map_html(fix)
            )
        }
        None => "<p><em>no location yet — waiting for an OwnTracks post to the Mac or a GPX sync</em></p>".to_string(),
    };
    let raw_fields = own_rec
        .as_ref()
        .and_then(|r| r.raw_json.as_ref())
        .and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
        .map(|v| {
            let get = |k: &str| {
                v[k].as_str().map(|s| s.to_string()).or_else(|| {
                    v[k].as_f64().map(|n| {
                        if n.fract() == 0.0 && n.abs() < 1e15 {
                            format!("{}", n as i64)
                        } else {
                            n.to_string()
                        }
                    })
                })
            };
            let cell = |k: &str| {
                get(k)
                    .map(|s| phonekit_domain::escape_html(&s))
                    .unwrap_or_else(|| "—".to_string())
            };
            format!(
                "<p>Last OwnTracks post (raw): batt {}% · acc {}m · bs {} · source {} · conn {} · m {}</p>",
                cell("batt"),
                cell("acc"),
                cell("bs"),
                cell("source"),
                cell("conn"),
                cell("m")
            )
        })
        .unwrap_or_default();
    let (today_miles, total_miles) = mac_store()
        .and_then(|store| store.all().ok())
        .map(|records| phonekit_domain::location_record::trip_miles_records(&records, now))
        .unwrap_or((0.0, 0.0));
    let mut rows = String::new();
    let recent = store
        .as_ref()
        .and_then(|s| s.history(20).ok())
        .unwrap_or_default();
    for rec in recent.iter().rev() {
        rows.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            fmt_epoch_local(rec.ts_epoch),
            rec.lat,
            rec.lon,
            rec.source.as_str()
        ));
    }
    if rows.is_empty() {
        rows = "<tr><td colspan=\"3\"><em>no history yet</em></td></tr>".to_string();
    }
    format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>phone location (mirror)</title>\
         <style>body{{font-family:system-ui,sans-serif;background:#111;color:#eee;max-width:720px;margin:2rem auto;padding:0 1rem}}a{{color:#8ab4ff}}pre{{background:#1c1c1c;padding:1rem;overflow-x:auto}}.map{{position:relative;width:384px;height:384px;overflow:hidden;border-radius:8px;margin:.5rem 0}}.map img{{position:absolute;width:256px;height:256px}}.marker{{position:absolute;width:14px;height:14px;background:#e33;border:2px solid #fff;border-radius:50%;left:185px;top:185px;box-shadow:0 0 4px #0008}}table{{border-collapse:collapse}}td{{padding:.2rem .6rem}}</style>\
         </head><body><h1>Phone location</h1>\
         <p><a href=\"/\">← mirror status</a> · Mac-hosted Tier-2 mirror (OwnTracks direct + GPX via Syncthing); phone page via tunnel is primary while Termux is up.</p>\
         {current}\
         <h2>Sources</h2><ul>{}{}{}</ul>{raw_fields}\
         <h2>Trip</h2><p>{today_miles:.1} mi today · {total_miles:.1} mi total (Mac-ingested history)</p>\
         <h2>Recent fixes</h2><table><tr><th>time</th><th>lat</th><th>lon</th><th>source</th></tr>{rows}</table>\
         </body></html>",
        source_row("OwnTracks (Mac ingest)", &own),
        source_row("GPX (Syncthing)", &gpx),
        source_row("Mac (CoreLocation/IP)", &mac_own),
    )
}

/// Reads one HTTP request, looping until the Content-Length body
/// is complete. A single `read()` is not enough: headers and body
/// can arrive in separate segments (observed 2026-12-13 — an
/// OwnTracks POST whose body landed in a second segment truncated
/// owntracks-last.json to zero bytes via the empty-body fallthrough).
fn read_ingest_request(stream: &mut TcpStream) -> String {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&buf[..pos]);
                    let content_length = headers
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                v.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    if buf.len() >= pos + 4 + content_length {
                        break;
                    }
                }
                if buf.len() > 65_536 {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&buf).to_string()
}

/// Syncthing-delivered phone photos on the Mac (same root `pregen`
/// thumbnails from).
fn mac_photos_dir() -> PathBuf {
    home().join(".tailscale/data/phone-photos")
}

/// Syncthing-delivered notes on the Mac (phone checkins land here).
fn mac_notes_dir() -> PathBuf {
    home().join(".tailscale/data/notes")
}

/// Shared with `pregen`: sha256(rel-path) keys, sips-generated.
fn mac_thumb_cache_dir() -> PathBuf {
    home().join(".tailscale/cache/thumb-cache")
}

fn mac_guarded_file(root: &std::path::Path, rel: &str) -> Option<PathBuf> {
    let canonical = root.join(rel).canonicalize().ok()?;
    let canonical_root = root.canonicalize().ok()?;
    if canonical.starts_with(&canonical_root) {
        Some(canonical)
    } else {
        None
    }
}

fn mac_gallery_entries_in(root: &std::path::Path) -> Vec<String> {
    let mut items: Vec<(std::time::SystemTime, String)> = phonekit_infra::scan(root)
        .iter()
        .filter(|(p, _)| phonekit_domain::is_image_path(p))
        .filter_map(|(p, (_, mtime))| {
            p.strip_prefix(root)
                .ok()
                .map(|rel| (*mtime, rel.display().to_string()))
        })
        .collect();
    // mtime desc, path asc on ties: scan() is a HashMap, so equal
    // mtimes would otherwise order arbitrarily (flaky).
    items.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    items.truncate(60);
    items.into_iter().map(|(_, rel)| rel).collect()
}

fn mac_gallery_entries() -> Vec<String> {
    mac_gallery_entries_in(&mac_photos_dir())
}

fn mac_thumb_bytes_in(
    mirror: &std::path::Path,
    cache: &std::path::Path,
    rel: &str,
) -> Option<Vec<u8>> {
    let source = mac_guarded_file(mirror, rel)?;
    let cache_path = cache.join(format!("{}.jpg", sha256_hex(rel)));
    if let Ok(bytes) = std::fs::read(&cache_path) {
        return Some(bytes);
    }
    std::fs::create_dir_all(cache).ok()?;
    let src = source.to_string_lossy().into_owned();
    let out = cache_path.to_string_lossy().into_owned();
    let status = Command::new("sips")
        .arg("-Z")
        .arg("480")
        .arg("-s")
        .arg("format")
        .arg("jpeg")
        .arg(&src)
        .arg("--out")
        .arg(&out)
        .status()
        .ok()?;
    if !status.success() {
        return None;
    }
    std::fs::read(&cache_path).ok()
}

fn mac_thumb_bytes(rel: &str) -> Option<Vec<u8>> {
    mac_thumb_bytes_in(&mac_photos_dir(), &mac_thumb_cache_dir(), rel)
}

fn mac_thumb_cache_count() -> usize {
    std::fs::read_dir(mac_thumb_cache_dir())
        .map(|rd| rd.count())
        .unwrap_or(0)
}

fn mac_notes_in(root: &std::path::Path) -> Vec<String> {
    let rels: Vec<String> = phonekit_infra::scan(root)
        .keys()
        .filter_map(|p| {
            p.strip_prefix(root)
                .ok()
                .map(|rel| rel.display().to_string())
        })
        .collect();
    phonekit_domain::md_notes(&rels)
}

fn mac_notes() -> Vec<String> {
    mac_notes_in(&mac_notes_dir())
}

fn mac_audit(kind: &str, detail: &str) {
    let ts = phonekit_infra::timestamp().unwrap_or_default();
    let line = format!("{ts} {kind} {detail}\n");
    let path = ingest_dir().join("audit.log");
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = file.write_all(line.as_bytes());
    }
}

fn mac_audit_tail() -> Vec<String> {
    let text = std::fs::read_to_string(ingest_dir().join("audit.log")).unwrap_or_default();
    let lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
    let start = lines.len().saturating_sub(10);
    lines[start..].to_vec()
}

fn mirror_device_name() -> String {
    let (phone_base, direct) = phone_page_base();
    let tunnel_status = phone_get(&phone_base, direct, "/status.json", "2");
    serde_json::from_str::<serde_json::Value>(&tunnel_status)
        .ok()
        .and_then(|v| v["device_name"].as_str().map(|s| s.to_string()))
        .unwrap_or_else(|| "phone (mirror)".to_string())
}

fn handle_mac_checkin(stream: &mut TcpStream, body: &str) {
    let ts = phonekit_infra::timestamp().unwrap_or_default();
    let content =
        phonekit_domain::render_checkin_md(&ts, body.trim(), mac_latest_location().as_ref());
    let dir = mac_notes_dir().join("checkins");
    let result = std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(dir.join(phonekit_domain::checkin_filename(&ts)), content));
    match result {
        Ok(()) => {
            mac_audit("checkin", body.trim());
            ingest_respond(stream, 200, "OK", "text/plain", "check-in saved");
        }
        Err(e) => ingest_respond(
            stream,
            500,
            "Internal Server Error",
            "text/plain",
            &e.to_string(),
        ),
    }
}

fn handle_mac_clip(stream: &mut TcpStream, body: &str) {
    let text = body.trim();
    let mut child = match Command::new("pbcopy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(e) => {
            ingest_respond(
                stream,
                500,
                "Internal Server Error",
                "text/plain",
                &format!("pbcopy: {e}"),
            );
            return;
        }
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    match child.wait() {
        Ok(status) if status.success() => {
            mac_audit("hook-clip", text);
            ingest_respond(stream, 200, "OK", "text/plain", "clipboard set");
        }
        _ => ingest_respond(
            stream,
            500,
            "Internal Server Error",
            "text/plain",
            "pbcopy failed",
        ),
    }
}

fn handle_mac_battery(stream: &mut TcpStream) {
    let (base, direct) = phone_page_base();
    let raw = phone_get(&base, direct, "/hook/battery", "5");
    if serde_json::from_str::<serde_json::Value>(raw.trim()).is_ok() {
        ingest_respond(stream, 200, "OK", "application/json", &raw);
    } else {
        ingest_respond(
            stream,
            503,
            "Service Unavailable",
            "application/json",
            "{\"error\":\"battery unavailable\"}",
        );
    }
}

fn handle_mac_sync(stream: &mut TcpStream) {
    mac_audit("hook-sync", "started");
    let photos = mac_photos_dir();
    let ssh_config = home().join(".tailscale/config/ssh-phone-config");
    std::thread::spawn(move || {
        let _ = std::fs::create_dir_all(&photos);
        let ssh_arg = format!("ssh -F {}", ssh_config.display());
        let dest = format!("{}/", photos.display());
        let _ = Command::new("rsync")
            .args(["-av", "-e", &ssh_arg, "phone:storage/shared/DCIM/", &dest])
            .status();
    });
    ingest_respond(stream, 202, "Accepted", "text/plain", "sync started");
}

fn handle_mac_settings_post(stream: &mut TcpStream, body: &str) {
    let fields = phonekit_domain::parse_form(body);
    let cfg =
        phonekit_domain::services::apply_settings_form(&phonekit_infra::read_config(), &fields);
    match phonekit_infra::write_config(&cfg) {
        Ok(()) => {
            mac_audit("settings", "saved");
            let html = phonekit_domain::render_settings_html(&cfg, true);
            ingest_respond(stream, 200, "OK", "text/html; charset=utf-8", &html);
        }
        Err(e) => ingest_respond(
            stream,
            500,
            "Internal Server Error",
            "text/plain",
            &e.to_string(),
        ),
    }
}

fn handle_ingest_stream(mut stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let request = read_ingest_request(&mut stream);
    let method = request.split_whitespace().next().unwrap_or("GET");
    let path = request
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .split('?')
        .next()
        .unwrap_or("/")
        .to_string();
    let body = request.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
    if path == "/healthz" {
        ingest_respond(&mut stream, 200, "OK", "text/plain", "ok");
    } else if path == "/owntracks" && method == "POST" {
        handle_ingest_post(&mut stream, &body);
    } else if path == "/events" && method == "POST" {
        handle_events_post(&mut stream, &body);
    } else if path == "/location.json" {
        match mac_latest_location() {
            Some(fix) => ingest_respond(
                &mut stream,
                200,
                "OK",
                "application/json",
                &phonekit_domain::render_location_json(&fix),
            ),
            None => ingest_respond(
                &mut stream,
                503,
                "Service Unavailable",
                "application/json",
                "{\"error\":\"no location yet\"}",
            ),
        }
    } else if path == "/status.json" {
        ingest_respond(
            &mut stream,
            200,
            "OK",
            "application/json",
            &phonekit_domain::render_status_json(&mirror_report()),
        );
    } else if path == "/location" {
        ingest_respond(&mut stream, 200, "OK", "text/html", &location_page_html());
    } else if path.starts_with("/tile/") {
        handle_tile(&mut stream, &path);
    } else if path == "/hook/checkin" && method == "POST" {
        handle_mac_checkin(&mut stream, &body);
    } else if path == "/hook/clip" && method == "POST" {
        handle_mac_clip(&mut stream, &body);
    } else if path == "/hook/battery" {
        handle_mac_battery(&mut stream);
    } else if path == "/hook/sync" && method == "POST" {
        handle_mac_sync(&mut stream);
    } else if path == "/hook/checkin" || path == "/hook/clip" || path == "/hook/sync" {
        ingest_respond(
            &mut stream,
            405,
            "Method Not Allowed",
            "text/plain",
            "POST only",
        );
    } else if path == "/gallery" {
        let entries = mac_gallery_entries();
        let html = phonekit_domain::render_gallery_html(&entries);
        std::thread::spawn(move || {
            for rel in &entries {
                let _ = mac_thumb_bytes(rel);
            }
        });
        ingest_respond(&mut stream, 200, "OK", "text/html; charset=utf-8", &html);
    } else if let Some(rel) = path.strip_prefix("/thumb/") {
        let rel_owned = rel.replace("%20", " ");
        match mac_thumb_bytes(&rel_owned) {
            Some(bytes) => ingest_respond_bytes(&mut stream, 200, "OK", "image/jpeg", &bytes),
            None => ingest_respond(&mut stream, 404, "Not Found", "text/plain", "not found"),
        }
    } else if let Some(rel) = path.strip_prefix("/img/") {
        let rel_owned = rel.replace("%20", " ");
        match mac_guarded_file(&mac_photos_dir(), &rel_owned).and_then(|p| std::fs::read(&p).ok()) {
            Some(bytes) => {
                let ct = if rel_owned.to_ascii_lowercase().ends_with(".png") {
                    "image/png"
                } else {
                    "image/jpeg"
                };
                ingest_respond_bytes(&mut stream, 200, "OK", ct, &bytes);
            }
            None => ingest_respond(&mut stream, 404, "Not Found", "text/plain", "not found"),
        }
    } else if path == "/settings" && method == "POST" {
        handle_mac_settings_post(&mut stream, &body);
    } else if path == "/settings" {
        let mut cfg = phonekit_infra::read_config();
        if cfg.device_name.is_none() {
            cfg.device_name = Some(mirror_device_name());
        }
        let html = phonekit_domain::render_settings_html(&cfg, false);
        ingest_respond(&mut stream, 200, "OK", "text/html; charset=utf-8", &html);
    } else if path == "/map" {
        let html = phonekit_domain::render_interactive_map_html(mac_latest_location().as_ref());
        ingest_respond(&mut stream, 200, "OK", "text/html; charset=utf-8", &html);
    } else if path == "/" || path == "/notes" || path == "/notes/" {
        ingest_respond(
            &mut stream,
            200,
            "OK",
            "text/html",
            &phonekit_domain::render_status_html(&mirror_report()),
        );
    } else if let Some(rel) = path.strip_prefix("/notes/") {
        let rel_owned = rel.replace("%20", " ");
        match phonekit_infra::render_note_at(&mac_notes_dir(), &rel_owned) {
            Some(html) => ingest_respond(&mut stream, 200, "OK", "text/html; charset=utf-8", &html),
            None => ingest_respond(&mut stream, 404, "Not Found", "text/plain", "not found"),
        }
    } else {
        ingest_respond(&mut stream, 404, "Not Found", "text/plain", "not found");
    }
}

fn handle_ingest_post(stream: &mut TcpStream, body: &str) {
    use phonekit_domain::location_record::{LocationRecord, LocationSource};
    let Some(store) = mac_store() else {
        ingest_respond(
            stream,
            500,
            "Internal Server Error",
            "text/plain",
            "store unavailable",
        );
        return;
    };
    let incoming = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| fix_from_value(&v));
    // Never touch the store with an unparseable/empty body: a
    // fragmented POST reads as empty (2026-12-13 truncation
    // incident). Accept with 200; the next complete POST supersedes.
    let Some(fix) = incoming else {
        ingest_respond(stream, 200, "OK", "text/plain", "ok");
        return;
    };
    let stored_tst = store
        .latest_by_source(LocationSource::OwnTracks)
        .ok()
        .flatten()
        .map(|r| r.ts_epoch);
    // Same stale-replay guard as the phone handler: OwnTracks
    // republishes cached fixes verbatim (same tst) when Android
    // serves from cache; never let those rewind the stored fix.
    if phonekit_domain::is_stale_fix(stored_tst, fix.tst_epoch) {
        ingest_respond(stream, 200, "OK", "text/plain", "ok");
        return;
    }
    let mut rec = match LocationRecord::from_fix(&fix, LocationSource::OwnTracks, "phone") {
        Some(r) => r,
        None => {
            ingest_respond(stream, 200, "OK", "text/plain", "ok");
            return;
        }
    };
    rec.raw_json = Some(body.to_string());
    if let Err(e) = store.insert(&rec, true) {
        ingest_respond(
            stream,
            500,
            "Internal Server Error",
            "text/plain",
            &format!("store insert: {e}"),
        );
        return;
    }
    ingest_respond(stream, 200, "OK", "text/plain", "ok");
}

/// Phone outbox drain endpoint: a JSON array of wire records
/// (`location_store::record_to_json`). INSERT OR IGNORE keeps retries
/// idempotent. Returns how many rows were new.
fn handle_events_post(stream: &mut TcpStream, body: &str) {
    let Some(store) = mac_store() else {
        ingest_respond(
            stream,
            500,
            "Internal Server Error",
            "text/plain",
            "store unavailable",
        );
        return;
    };
    let Ok(rows) = serde_json::from_str::<Vec<serde_json::Value>>(body) else {
        ingest_respond(stream, 200, "OK", "text/plain", "stored 0");
        return;
    };
    let mut stored = 0;
    for v in &rows {
        if let Some(rec) = phonekit_infra::location_store::record_from_json(v)
            && store.insert(&rec, true).unwrap_or(false)
        {
            stored += 1;
        }
    }
    ingest_respond(stream, 200, "OK", "text/plain", &format!("stored {stored}"));
}

/// Mac ingest receiver: `phonekit-mac ingest` (long-running).
/// Exposed on the tailnet by `tailscale serve` -> 127.0.0.1:8401.
fn ingest() -> ! {
    // One-time legacy import into the canonical store: the pre-DB
    // JSONL files stay on disk untouched, rows collapse on the
    // natural key so this is safe to repeat every startup.
    if let Some(store) = mac_store() {
        use phonekit_domain::location_record::LocationSource;
        let dir = ingest_dir();
        let imported = store
            .import_jsonl(
                &dir.join("owntracks-history.jsonl"),
                LocationSource::OwnTracks,
                "phone",
            )
            .unwrap_or(0);
        let last = std::fs::read_to_string(dir.join("owntracks-last.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| fix_from_value(&v))
            .and_then(|f| {
                phonekit_domain::location_record::LocationRecord::from_fix(
                    &f,
                    LocationSource::OwnTracks,
                    "phone",
                )
            });
        if let Some(rec) = last {
            let _ = store.insert(&rec, true);
        }
        sync_gpx_into_store(&store);
        println!(
            "store: {} row(s), {imported} imported from legacy jsonl",
            store.count().unwrap_or(0)
        );
    }
    // Track the Mac's own location into the same store every 5 min:
    // when the phone is dead (or its GPS frozen) the Mac is the only
    // witness of movement. Own thread so probes never block serving.
    std::thread::spawn(|| {
        loop {
            if let Some(store) = mac_store() {
                record_mac_location(&store);
            }
            std::thread::sleep(Duration::from_secs(300));
        }
    });
    let addr = ("127.0.0.1", INGEST_PORT);
    let listener = TcpListener::bind(addr).expect("bind ingest listener");
    println!("phonekit-mac ingest serving http://{}:{}/", addr.0, addr.1);
    for stream in listener.incoming() {
        match stream {
            Ok(s) => {
                std::thread::spawn(|| handle_ingest_stream(s));
            }
            Err(_) => continue,
        }
    }
    std::process::exit(1)
}

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    let cmd = argv.get(1).cloned().unwrap_or_else(|| "doctor".to_string());
    let ok = match cmd.as_str() {
        "doctor" => doctor(),
        "pregen" => pregen(),
        "status" => status(),
        "tunnel" => tunnel(),
        "deploy" => deploy(),
        "provision" => {
            let dry = argv.iter().any(|a| a == "--dry-run");
            let dir = argv
                .iter()
                .position(|a| a == "--dotfiles")
                .and_then(|i| argv.get(i + 1))
                .map(|s| s.as_str());
            provision(dir, dry)
        }
        "smoke" => smoke(),
        "check" => gates(),
        "swiftbar" => swiftbar(),
        "locate" => locate(),
        "ingest" => {
            ingest();
        }
        _ => {
            eprintln!(
                "usage: phonekit-mac <doctor|pregen|status|tunnel|deploy|provision|smoke|check|swiftbar|locate|ingest>"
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
    fn ingest_fix_from_owntracks_value() {
        let v: serde_json::Value = serde_json::from_str(
            "{\"lat\":34.4995391,\"lon\":-79.3095272,\"tst\":1797061573,\"vel\":3.5,\"cog\":90.0}",
        )
        .expect("valid json");
        let fix = fix_from_value(&v).expect("fix parses");
        assert_eq!(fix.lat, 34.4995391);
        assert_eq!(fix.tst_epoch, Some(1_797_061_573));
        assert_eq!(fix.speed_mps, Some(3.5));
        assert_eq!(fix_from_value(&serde_json::json!({"foo": 1})), None);
    }

    #[test]
    fn tile_path_parsing() {
        assert_eq!(
            parse_tile_path("/tile/15/100/200.png"),
            Some((15, 100, 200))
        );
        assert_eq!(parse_tile_path("/tile/0/0/0.png"), Some((0, 0, 0)));
        assert_eq!(parse_tile_path("/tile/25/0/0.png"), None);
        assert_eq!(parse_tile_path("/tile/a/b/c.png"), None);
        assert_eq!(parse_tile_path("/tile/15/100/200"), None);
        assert_eq!(parse_tile_path("/tile/15/100/200.png/extra"), None);
        assert_eq!(parse_tile_path("/location"), None);
    }

    #[test]
    fn extract_apikey_like_text() {
        assert_eq!(
            extract_between("<apikey>XYZ</apikey>", "<apikey>", "</apikey>").as_deref(),
            Some("XYZ")
        );
    }

    fn tmp_root(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("phonekit-mac-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp dir");
        dir
    }

    #[test]
    fn gallery_entries_filters_images_and_sorts_newest_first() {
        let root = tmp_root("gallery");
        let cam = root.join("Camera");
        std::fs::create_dir_all(&cam).expect("cam dir");
        std::fs::write(cam.join("a.jpg"), "a").expect("a.jpg");
        std::fs::write(root.join("notes.txt"), "x").expect("notes.txt");
        std::fs::write(cam.join("b.jpg"), "b").expect("b.jpg");
        // Derive the expectation from real mtimes: writes can share a
        // timestamp, in which case the path tiebreak decides.
        let mtime = |p: &str| {
            std::fs::metadata(root.join(p))
                .expect("metadata")
                .modified()
                .expect("mtime")
        };
        let mut expected = vec![
            (mtime("Camera/a.jpg"), "Camera/a.jpg".to_string()),
            (mtime("Camera/b.jpg"), "Camera/b.jpg".to_string()),
        ];
        expected.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let expected: Vec<String> = expected.into_iter().map(|(_, s)| s).collect();
        assert_eq!(mac_gallery_entries_in(&root), expected);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn thumb_bytes_guards_traversal_and_serves_cache() {
        let root = tmp_root("thumb");
        let cache = root.join("cache");
        let cam = root.join("Camera");
        std::fs::create_dir_all(&cam).expect("cam dir");
        std::fs::create_dir_all(&cache).expect("cache dir");
        std::fs::write(cam.join("x.jpg"), "src").expect("x.jpg");
        let secret_name = format!("phonekit-mac-test-secret-{}.jpg", std::process::id());
        let secret = std::env::temp_dir().join(&secret_name);
        std::fs::write(&secret, "secret").expect("secret");
        std::fs::write(
            cache.join(format!("{}.jpg", sha256_hex("Camera/x.jpg"))),
            [0xFF, 0xD8, 0xFF],
        )
        .expect("seed thumb cache");
        assert_eq!(
            mac_thumb_bytes_in(&root, &cache, "Camera/x.jpg").as_deref(),
            Some(&[0xFF, 0xD8, 0xFF][..])
        );
        assert_eq!(
            mac_thumb_bytes_in(&root, &cache, &format!("../{secret_name}")),
            None
        );
        let _ = std::fs::remove_file(&secret);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn notes_in_lists_markdown_recursively() {
        let root = tmp_root("notes");
        let checkins = root.join("checkins");
        std::fs::create_dir_all(&checkins).expect("checkins dir");
        std::fs::write(root.join("README.md"), "# hi").expect("README.md");
        std::fs::write(checkins.join("a.md"), "# a").expect("a.md");
        std::fs::write(root.join("blob.bin"), "x").expect("blob.bin");
        let notes = mac_notes_in(&root);
        assert_eq!(notes.len(), 2);
        assert!(notes.contains(&"README.md".to_string()));
        assert!(notes.contains(&"checkins/a.md".to_string()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn provision_plan_lines_cover_both_paths() {
        let lines = provision_plan_lines(std::path::Path::new("/home/u/dev/phone-dotfiles"), true);
        assert!(
            lines.iter().any(|l| l.contains("rsync -av --exclude .git")),
            "{lines:?}"
        );
        assert!(lines.iter().any(|l| l.contains("age -d")), "{lines:?}");
        assert!(
            lines
                .iter()
                .any(|l| l.contains("sh ~/phone-dotfiles/bootstrap.sh")),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l.contains("phonekit bootstrap")),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l.contains("aarch64-linux-android")),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l.contains("phonekit-bin")),
            "{lines:?}"
        );
        assert!(lines.iter().any(|l| l.contains("doctor")), "{lines:?}");
        let no_secrets = provision_plan_lines(std::path::Path::new("/x"), false);
        assert!(
            !no_secrets.iter().any(|l| l.contains("age -d")),
            "{no_secrets:?}"
        );
    }

    #[test]
    fn ensure_authorized_key_appends_once() {
        let root = tmp_root("authorized");
        let path = root.join(".ssh/authorized_keys");
        assert!(ensure_authorized_key_at(&path, "test-key-one joe@mac"));
        assert!(ensure_authorized_key_at(&path, "test-key-one joe@mac"));
        assert!(ensure_authorized_key_at(&path, "test-key-two other@mac"));
        let text = std::fs::read_to_string(&path).expect("read");
        assert_eq!(text.matches("test-key-one").count(), 1);
        assert_eq!(text.matches("test-key-two").count(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn find_ndk_clang_locates_fake_ndk_tree() {
        let root = tmp_root("ndk");
        let clang = root.join(
            "26.3.11579264/toolchains/llvm/prebuilt/darwin-x86_64/bin/aarch64-linux-android24-clang",
        );
        std::fs::create_dir_all(clang.parent().expect("parent")).expect("mkdir");
        std::fs::write(&clang, "").expect("fake clang");
        assert_eq!(find_ndk_clang_in(std::slice::from_ref(&root)), Some(clang));
        assert_eq!(find_ndk_clang_in(&[root.join("nowhere")]), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
