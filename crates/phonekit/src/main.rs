// Composition root: this file wires domain services to infra adapters and
// dispatches CLI commands. It must not grow business rules.
// TODO(solid/composition-root): move the use-case logic below into
// phonekit-domain services and leave only wiring + dispatch here:
// - run_watch: hourly battery/netinfo logging, alert emission,
//   post-sync EXIF indexing orchestration (main.rs run_watch body)
// - run_dedupe: DCIM-only quarantine policy (filter to dcim prefix,
//   keeper-per-hash) -> domain DedupeService
// - run_rename_photos: taken-names construction + collision planning
//   -> domain PhotoRenamer
// - run_index_photos / index_changed_files: -> domain service over
//   DirectoryScanner + ExifExtractor ports (see phonekit-domain ports/)
use domain::{
    battery_alert, battery_line, dedupe_groups, format_battery_line, format_dedupe_report,
    format_index_line, format_netinfo_line, format_storage_report, is_image_path,
    quarantine_candidates, rename_target, render_status_text, run_once, BatteryProbe, WatchState,
};
use phonekit_domain as domain;
use phonekit_infra as infra;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

const USAGE: &str = "usage: phonekit <battery|log-battery|watch|serve|clip|dedupe|rename-photos|index-photos|netinfo|storage-report|qr|gitbackup|logship|bwtest|status|clean|location|gps-poll>";

fn battery_log_path() -> PathBuf {
    infra::home().join("battery.log")
}

fn log_battery_now() -> Result<String, domain::PhonekitError> {
    let line = battery_line(&infra::TermuxBatteryProbe, &infra::timestamp()?)?;
    infra::append_line(&battery_log_path(), &line)?;
    Ok(line)
}

fn quiet_period() -> Duration {
    if let Some(q) = infra::read_config().watch_quiet_secs {
        return Duration::from_secs(domain::valid_quiet_secs(q));
    }
    let secs = std::env::var("PHONEKIT_QUIET_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(60);
    Duration::from_secs(secs)
}

fn index_changed_files(dcim: &std::path::Path, changed: &[PathBuf]) {
    for file in changed {
        if !is_image_path(file) {
            continue;
        }
        let info = infra::extract_exif(file);
        let size = std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
        let rel = file
            .strip_prefix(dcim)
            .unwrap_or(file)
            .display()
            .to_string();
        let line = format_index_line(&rel, size, &info);
        let _ = infra::append_line(&infra::home().join("photo-index.jsonl"), &line);
    }
}

fn run_watch() -> Result<(), domain::PhonekitError> {
    let dcim = infra::dcim_dir();
    let sync = infra::RsyncPhotoSync;
    let mut state = WatchState::new(quiet_period());
    state.prime(infra::scan(&dcim));
    println!("watching {} (quiet {:?})", dcim.display(), quiet_period());
    let mut last_battery_log = Instant::now();
    // First GPS poll fires on the first loop pass (backdated 15 min),
    // not after a full interval of stale coords.
    let mut last_gps_poll = Instant::now()
        .checked_sub(Duration::from_secs(900))
        .unwrap_or_else(Instant::now);
    let mut prev_battery: Option<domain::BatteryReading> = None;
    loop {
        std::thread::sleep(Duration::from_secs(domain::duty_poll_secs(
            prev_battery.as_ref(),
        )));
        let changed = run_once(
            &mut state,
            &sync,
            &dcim,
            infra::scan(&dcim),
            SystemTime::now(),
        )?;
        if !changed.is_empty() {
            println!(
                "synced {} file(s): {}",
                changed.len(),
                changed
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            index_changed_files(&dcim, &changed);
        }
        if last_battery_log.elapsed() >= Duration::from_secs(3600) {
            let ts = infra::timestamp().unwrap_or_default();
            let mut skip_logs = false;
            match infra::TermuxBatteryProbe.read() {
                Ok(reading) => {
                    let line = format_battery_line(&reading, &ts);
                    skip_logs = domain::duty_skip_logs(&reading);
                    if !skip_logs {
                        let _ = infra::append_line(&battery_log_path(), &line);
                    }
                    println!("{line}");
                    if let Some(prev) = &prev_battery {
                        if let Some(kind) = battery_alert(prev, &reading) {
                            let _ = infra::write_alert(kind, &line);
                            println!("alert {kind}: {line}");
                        }
                    }
                    prev_battery = Some(reading);
                }
                Err(e) => eprintln!("battery log failed: {e}"),
            }
            if !skip_logs {
                let netline = format_netinfo_line(&ts, &infra::net_addrs());
                let _ = infra::append_line(&infra::home().join("netinfo.log"), &netline);
            }
            last_battery_log = Instant::now();
        }
        // Fallback location poll via Termux:API, independent of the
        // OwnTracks app (whose background service can replay a cached
        // fix indefinitely — 2026-12-12). Silent on failure: a missing
        // Termux:API app would otherwise spam the service log every
        // cycle; doctor's stale-location check surfaces it instead.
        // Skipped at critical battery like the hourly logs.
        if last_gps_poll.elapsed() >= Duration::from_secs(900) {
            let low_battery = prev_battery
                .as_ref()
                .map(domain::duty_skip_logs)
                .unwrap_or(false);
            if !low_battery {
                if let Ok(fix) = infra::poll_termux_location("network") {
                    println!("gps poll ok: {}", domain::render_location_json(&fix));
                    // Same persistent-store path as OwnTracks posts.
                    let _ = infra::location_store::record_location(
                        &fix,
                        domain::location_record::LocationSource::Termux,
                    );
                }
            }
            // Drain the location outbox alongside the poll (queued rows
            // from posts that happened while the Mac was unreachable).
            if let Ok(store) = infra::location_store::phone_location_store() {
                let _ = infra::location_store::sync_location_outbox(&store);
            }
            last_gps_poll = Instant::now();
        }
    }
}

fn run_index_photos() -> Result<(), domain::PhonekitError> {
    let dcim = infra::dcim_dir();
    let snap = infra::scan(&dcim);
    let mut paths: Vec<_> = snap.keys().filter(|p| is_image_path(p)).collect();
    paths.sort();
    let mut count = 0;
    for path in &paths {
        let info = infra::extract_exif(path);
        let rel = path
            .strip_prefix(&dcim)
            .unwrap_or(path)
            .display()
            .to_string();
        let line = format_index_line(&rel, snap[*path].0, &info);
        infra::append_line(&infra::home().join("photo-index.jsonl"), &line)?;
        count += 1;
    }
    println!("indexed {count} image(s) -> ~/photo-index.jsonl");
    Ok(())
}

fn run_clip(args: &[String]) -> Result<(), domain::PhonekitError> {
    match args.get(2).map(|s| s.as_str()) {
        Some("get") => {
            println!("{}", infra::clipboard_get()?);
            Ok(())
        }
        Some("set") => {
            let start = 3.min(args.len());
            let text = args[start..].join(" ");
            if text.is_empty() {
                println!("usage: phonekit clip set <text>");
                return Ok(());
            }
            infra::clipboard_set(&text)?;
            println!("clipboard set ({} chars)", text.len());
            Ok(())
        }
        _ => {
            println!("usage: phonekit clip <get|set text>");
            Ok(())
        }
    }
}

fn run_dedupe(args: &[String]) -> Result<(), domain::PhonekitError> {
    let shared = infra::home().join("storage").join("shared");
    let roots = vec![
        shared.join("DCIM"),
        shared.join("Download"),
        shared.join("Pictures"),
    ];
    let by_hash = infra::hash_dupes(&roots);
    let groups = dedupe_groups(&by_hash);
    if args.iter().any(|a| a == "--quarantine") {
        // Only DCIM duplicates are moved; one keeper per hash stays put.
        let dcim_prefix = format!("{}/", infra::dcim_dir().display());
        let dcim_groups: Vec<(String, Vec<String>)> = groups
            .iter()
            .map(|(h, ps)| {
                (
                    h.clone(),
                    ps.iter()
                        .filter(|p| p.starts_with(&dcim_prefix))
                        .cloned()
                        .collect::<Vec<String>>(),
                )
            })
            .filter(|(_, ps)| ps.len() > 1)
            .collect();
        let candidates = quarantine_candidates(&dcim_groups);
        if candidates.is_empty() {
            println!("no DCIM duplicates to quarantine");
            return Ok(());
        }
        for candidate in &candidates {
            println!("quarantine {candidate}");
        }
        let moved = infra::move_to_quarantine(&candidates)?;
        println!("quarantined {moved} file(s) -> Download/phonekit-quarantine/");
        return Ok(());
    }
    let report = format_dedupe_report(&groups);
    infra::append_line(&infra::home().join("dedupe-report.txt"), &report)?;
    println!("{report}");
    Ok(())
}

fn run_rename_photos(args: &[String]) -> Result<(), domain::PhonekitError> {
    let apply = args.iter().any(|a| a == "--apply");
    let dcim = infra::dcim_dir();
    let snap = infra::scan(&dcim);
    let mut paths: Vec<_> = snap.keys().filter(|p| is_image_path(p)).collect();
    paths.sort();
    let mut taken: std::collections::HashMap<PathBuf, std::collections::HashSet<String>> =
        std::collections::HashMap::new();
    for p in snap.keys() {
        if let (Some(parent), Some(name)) = (p.parent(), p.file_name()) {
            taken
                .entry(parent.to_path_buf())
                .or_default()
                .insert(name.to_string_lossy().to_string());
        }
    }
    let mut planned = 0;
    let mut skipped = 0;
    for path in &paths {
        let info = infra::extract_exif(path);
        let Some(dt) = &info.datetime_original else {
            skipped += 1;
            continue;
        };
        let parent = path.parent().unwrap_or(&dcim).to_path_buf();
        let current = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_string();
        let dir_taken = taken.entry(parent.clone()).or_default();
        dir_taken.remove(&current);
        let target = rename_target(dt, &ext, dir_taken);
        if target == current {
            continue;
        }
        let dest = parent.join(&target);
        println!("{} -> {}", path.display(), dest.display());
        planned += 1;
        if apply {
            std::fs::rename(path, &dest).map_err(|e| {
                domain::PhonekitError::Io(format!("rename {}: {e}", path.display()))
            })?;
        }
    }
    let mode = if apply {
        "applied"
    } else {
        "planned (dry run)"
    };
    println!("{planned} rename(s) {mode}, {skipped} skipped (no EXIF date)");
    Ok(())
}

fn run() -> Result<(), domain::PhonekitError> {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).cloned().unwrap_or_default();
    match cmd.as_str() {
        "battery" => {
            let line = battery_line(&infra::TermuxBatteryProbe, &infra::timestamp()?)?;
            println!("{line}");
            Ok(())
        }
        "log-battery" => {
            let line = log_battery_now()?;
            println!("{line}");
            Ok(())
        }
        "watch" => run_watch(),
        "serve" => infra::serve(),
        "clip" => run_clip(&args),
        "dedupe" => run_dedupe(&args),
        "rename-photos" => run_rename_photos(&args),
        "index-photos" => run_index_photos(),
        "qr" => {
            let text = if args.iter().any(|a| a == "--clipboard") {
                infra::clipboard_get()?
            } else {
                let start = 2.min(args.len());
                args[start..]
                    .iter()
                    .filter(|a| a.as_str() != "--clipboard")
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            if text.is_empty() {
                println!("usage: phonekit qr <text>");
                return Ok(());
            }
            let path = infra::make_qr_png(&text)?;
            println!("{}", path.display());
            Ok(())
        }
        "gitbackup" => {
            let n = infra::git_backup()?;
            println!("bundled {n} repo(s)");
            Ok(())
        }
        "logship" => {
            let n = infra::ship_logs()?;
            println!("shipped {n} log file(s)");
            Ok(())
        }
        "bwtest" => {
            let line = infra::bwtest()?;
            infra::append_line(&infra::home().join("bwtest.log"), &line)?;
            println!("{line}");
            Ok(())
        }
        "status" => {
            println!("{}", render_status_text(&infra::gather_status()));
            Ok(())
        }
        "clean" => {
            let logs = [
                "battery.log",
                "netinfo.log",
                "bwtest.log",
                "storage-report.log",
                "photo-index.jsonl",
            ];
            for name in logs {
                let rotated = infra::rotate_if_large(&infra::home().join(name), 2 * 1024 * 1024)?;
                println!("{name}: {}", if rotated { "rotated (>2MiB)" } else { "ok" });
            }
            let thumb_bytes = infra::dir_total_bytes(&infra::home().join("thumb-cache"));
            println!("thumb-cache: {} MiB", thumb_bytes / 1024 / 1024);
            Ok(())
        }
        "location" => {
            match infra::latest_location() {
                Some(fix) => println!("{}", domain::render_location_json(&fix)),
                None => println!(
                    "no location yet (OwnTracks post, GPS Logger GPX, or termux-location poll)"
                ),
            }
            Ok(())
        }
        "gps-poll" => {
            // Manual/test poll: `phonekit gps-poll [network|gps|passive]`.
            // Errors propagate (unlike the silent watch-loop poll) so
            // `phonekit-mac doctor` follow-up checks can see why.
            let provider = args.get(2).map(|s| s.as_str()).unwrap_or("network");
            let fix = infra::poll_termux_location(provider)?;
            println!("{}", domain::render_location_json(&fix));
            let pushed = infra::location_store::record_location(
                &fix,
                domain::location_record::LocationSource::Termux,
            );
            println!("stored in outbox, pushed {pushed} row(s) to mac");
            Ok(())
        }
        "netinfo" => {
            let line = format_netinfo_line(&infra::timestamp()?, &infra::net_addrs());
            println!("{line}");
            Ok(())
        }
        "storage-report" => {
            let report = format_storage_report(&infra::storage_rows());
            infra::append_line(&infra::home().join("storage-report.log"), &report)?;
            println!("{report}");
            Ok(())
        }
        _ => {
            println!("{USAGE}");
            Ok(())
        }
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("phonekit: {e}");
        std::process::exit(1);
    }
}
