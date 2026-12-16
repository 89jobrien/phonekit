// Composition root: this file wires domain services to infra adapters and
// dispatches CLI commands. It must not grow business rules.
// TODO(solid/composition-root): remaining use-case logic moves to
// phonekit-domain services (see services/mod.rs): StatusAssembler from
// gather_status. Watch-loop mechanics (sleep/print/append) stay here by
// design.
use domain::{
    battery_line, dedupe_groups, format_battery_line, format_dedupe_report, format_netinfo_line,
    format_storage_report, render_status_text, run_once, DirectoryScanner, WatchState,
};
use phonekit_domain as domain;
use phonekit_domain::services::{
    battery_poll, dedupe_quarantine_candidates, format_index_entries, plan_renames,
};
use phonekit_infra as infra;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

const USAGE: &str = "usage: phonekit <battery|log-battery|watch|serve|up|bootstrap|dotfiles|clip|dedupe|rename-photos|index-photos|netinfo|storage-report|qr|gitbackup|logship|bwtest|status|clean|location|gps-poll>";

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
    let entries: Vec<(PathBuf, u64)> = changed
        .iter()
        .map(|file| {
            (
                file.to_path_buf(),
                std::fs::metadata(file).map(|m| m.len()).unwrap_or(0),
            )
        })
        .collect();
    for line in format_index_entries(dcim, &entries, &infra::KamadakExifExtractor) {
        let _ = infra::append_line(&infra::home().join("photo-index.jsonl"), &line);
    }
}

fn run_watch() -> Result<(), domain::PhonekitError> {
    let dcim = infra::dcim_dir();
    let sync = infra::RsyncPhotoSync::from_config();
    let mut state = WatchState::new(quiet_period());
    state.prime(infra::FilesystemScanner.scan(&dcim));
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
            infra::FilesystemScanner.scan(&dcim),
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
            match battery_poll(&infra::TermuxBatteryProbe, prev_battery.as_ref()) {
                Ok(poll) => {
                    let line = format_battery_line(&poll.reading, &ts);
                    skip_logs = poll.skip_logs;
                    if !skip_logs {
                        let _ = infra::append_line(&battery_log_path(), &line);
                    }
                    println!("{line}");
                    if let Some(kind) = poll.alert {
                        let _ = infra::write_alert(kind, &line);
                        println!("alert {kind}: {line}");
                    }
                    prev_battery = Some(poll.reading);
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
    let snap = infra::FilesystemScanner.scan(&dcim);
    let mut entries: Vec<(PathBuf, u64)> = snap
        .iter()
        .map(|(path, (size, _))| (path.to_path_buf(), *size))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let lines = format_index_entries(&dcim, &entries, &infra::KamadakExifExtractor);
    for line in &lines {
        infra::append_line(&infra::home().join("photo-index.jsonl"), line)?;
    }
    println!("indexed {} image(s) -> ~/photo-index.jsonl", lines.len());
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
        let candidates = dedupe_quarantine_candidates(&groups, &dcim_prefix);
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
    let snap = infra::FilesystemScanner.scan(&dcim);
    let plan = plan_renames(&snap, &dcim, &infra::KamadakExifExtractor);
    for (from, to) in &plan.renames {
        println!("{} -> {}", from.display(), to.display());
        if apply {
            std::fs::rename(from, to).map_err(|e| {
                domain::PhonekitError::Io(format!("rename {}: {e}", from.display()))
            })?;
        }
    }
    let mode = if apply {
        "applied"
    } else {
        "planned (dry run)"
    };
    println!(
        "{} rename(s) {mode}, {} skipped (no EXIF date)",
        plan.renames.len(),
        plan.skipped_no_exif
    );
    Ok(())
}

fn dotfiles_root_arg(args: &[String]) -> PathBuf {
    args.iter()
        .position(|a| a == "--from")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from)
        .unwrap_or_else(infra::dotfiles::default_dotfiles_root)
}

fn run_bootstrap(args: &[String]) -> Result<(), domain::PhonekitError> {
    let dry_run = args.iter().any(|a| a == "--dry-run");
    infra::bootstrap(dotfiles_root_arg(args), dry_run)
}

fn run_dotfiles(args: &[String]) -> Result<(), domain::PhonekitError> {
    match args.get(2).map(|s| s.as_str()) {
        Some("status") => {
            let json = args.iter().any(|a| a == "--json");
            println!("{}", infra::dotfiles_status(dotfiles_root_arg(args), json)?);
            Ok(())
        }
        Some("export") => {
            let report = infra::dotfiles_export(dotfiles_root_arg(args))?;
            for path in &report.written {
                println!("exported {path}");
            }
            for line in &report.review_lines {
                println!("{line}");
            }
            if !report.review_lines.is_empty() {
                println!("review snapshot changes, then commit from the Mac");
            }
            Ok(())
        }
        _ => {
            println!("usage: phonekit dotfiles <status|export> [--from DIR] [--json]");
            Ok(())
        }
    }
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
        "up" => infra::bring_up(),
        "bootstrap" => run_bootstrap(&args),
        "dotfiles" => run_dotfiles(&args),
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
