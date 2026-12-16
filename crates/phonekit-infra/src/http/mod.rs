//! HTTP driving adapter: request parsing + routing + responses.

use crate::*;
use phonekit_domain::{BatteryProbe, ConfigStore, PhonekitError};
use std::io::Write;
use std::path::PathBuf;
use std::time::SystemTime;

const DEFAULT_SERVE_ADDR: &str = "127.0.0.1:8399";

pub(crate) fn serve_addr() -> String {
    read_config()
        .serve_addr
        .unwrap_or_else(|| DEFAULT_SERVE_ADDR.to_string())
}

/// HTTP adapter with constructor-injected dependencies. The composition
/// root (`serve` below) builds the default one.
pub struct HttpServer {
    config: config_store::FileConfigStore,
    history: FileLocationHistory,
    status: TermuxStatusSource,
    battery: TermuxBatteryProbe,
    addr: String,
    home: PathBuf,
}

impl HttpServer {
    pub fn new(
        config: config_store::FileConfigStore,
        history: FileLocationHistory,
        status: TermuxStatusSource,
        battery: TermuxBatteryProbe,
        addr: String,
        home: PathBuf,
    ) -> Self {
        HttpServer {
            config,
            history,
            status,
            battery,
            addr,
            home,
        }
    }

    /// Config through the injected store; a broken file is logged and
    /// treated as defaults (same as the retained `read_config` wrapper).
    fn config(&self) -> phonekit_domain::PhonekitConfig {
        self.config.load_or_default()
    }

    fn status_report(&self) -> phonekit_domain::StatusReport {
        use phonekit_domain::StatusSource as _;
        phonekit_domain::services::assemble_status(self.status.snapshot())
    }
}

fn render_note(rel: &str) -> Option<String> {
    render_note_at(&notes_dir(), rel)
}

pub fn render_note_at(root: &std::path::Path, rel: &str) -> Option<String> {
    let joined = root.join(rel);
    let canonical = joined.canonicalize().ok()?;
    let canonical_root = root.canonicalize().ok()?;
    if !canonical.starts_with(&canonical_root) {
        return None;
    }
    let md = std::fs::read_to_string(&canonical).ok()?;
    let mut body = String::new();
    pulldown_cmark::html::push_html(&mut body, pulldown_cmark::Parser::new(&md));
    Some(format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>body{{font-family:system-ui,sans-serif;background:#111;color:#eee;max-width:720px;margin:2rem auto;padding:0 1rem;line-height:1.5}}a{{color:#8ab4ff}}pre{{overflow-x:auto}}</style></head><body><p><a href=\"/\">← status</a></p>{body}</body></html>",
        phonekit_domain::escape_html(rel)
    ))
}

fn respond(
    stream: &mut std::net::TcpStream,
    code: u16,
    text: &str,
    content_type: &str,
    body: &str,
) {
    let response = format!(
        "HTTP/1.1 {code} {text}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
}

fn dcim_file(rel: &str) -> Option<PathBuf> {
    let root = dcim_dir();
    let canonical = root.join(rel).canonicalize().ok()?;
    let canonical_root = root.canonicalize().ok()?;
    if canonical.starts_with(&canonical_root) {
        Some(canonical)
    } else {
        None
    }
}

pub fn gallery_entries() -> Vec<String> {
    let dcim = dcim_dir();
    let snap = scan(&dcim);
    let mut items: Vec<(SystemTime, String)> = snap
        .iter()
        .filter(|(p, _)| phonekit_domain::is_image_path(p))
        .filter_map(|(p, (_, mtime))| {
            p.strip_prefix(&dcim)
                .ok()
                .map(|rel| (*mtime, rel.display().to_string()))
        })
        .collect();
    items.sort_by_key(|a| std::cmp::Reverse(a.0));
    items.truncate(60);
    items.into_iter().map(|(_, rel)| rel).collect()
}

fn thumb_bytes(rel: &str) -> Option<Vec<u8>> {
    let source = dcim_file(rel)?;
    let cache_dir = home().join("thumb-cache");
    std::fs::create_dir_all(&cache_dir).ok()?;
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(rel.as_bytes());
    let cache_path = cache_dir.join(format!("{:x}.jpg", hasher.finalize()));
    if let Ok(bytes) = std::fs::read(&cache_path) {
        return Some(bytes);
    }
    let img = image::open(&source).ok()?;
    let thumb = img.thumbnail(480, 480);
    let mut out = std::io::Cursor::new(Vec::new());
    thumb.write_to(&mut out, image::ImageFormat::Jpeg).ok()?;
    let bytes = out.into_inner();
    let _ = std::fs::write(&cache_path, &bytes);
    Some(bytes)
}

fn respond_bytes(
    stream: &mut std::net::TcpStream,
    code: u16,
    text: &str,
    content_type: &str,
    body: &[u8],
    cache_control: &str,
) {
    let header = format!(
        "HTTP/1.1 {code} {text}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: {cache_control}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
}

pub fn serve() -> Result<(), PhonekitError> {
    HttpServer::new(
        default_config_store(),
        FileLocationHistory::new(home()),
        TermuxStatusSource::new(home()),
        TermuxBatteryProbe,
        serve_addr(),
        home(),
    )
    .serve()
}

impl HttpServer {
    pub fn serve(&self) -> Result<(), PhonekitError> {
        let listener = std::net::TcpListener::bind(&self.addr)
            .map_err(|e| PhonekitError::Io(format!("bind {}: {e}", self.addr)))?;
        println!("serving http://{}/", self.addr);
        std::thread::scope(|scope| {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    continue;
                };
                // Thread per connection: thumbnail decodes must run in
                // parallel, not serialize behind each other (gallery was
                // ~1 photo/5-10s).
                scope.spawn(move || self.handle_stream(stream));
            }
        });
        Ok(())
    }
}

/// Reads one HTTP request, looping until the Content-Length body
/// is complete. A single `read()` returns whatever segment arrived
/// first — headers and body in separate segments read as an empty
/// body, which the /owntracks handler would then write over the
/// stored fix (truncating it; observed on the Mac mirror 2026-12-13).
fn read_http_request(stream: &mut std::net::TcpStream) -> String {
    use std::io::Read as _;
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

impl HttpServer {
    fn handle_stream(&self, mut stream: std::net::TcpStream) {
        {
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            let request = read_http_request(&mut stream);
            let method = request
                .split_whitespace()
                .next()
                .unwrap_or("GET")
                .to_string();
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
                respond(&mut stream, 200, "OK", "text/plain", "ok");
            } else if path == "/owntracks" {
                if method == "POST" {
                    // Stale-replay guard: OwnTracks re-publishes its retained
                    // cached fix verbatim (same tst) when Android serves it
                    // from cache — on 2026-12-12 it did so every 2 minutes for
                    // 16h while the phone drove elsewhere, freezing the status
                    // page coords. Never let such a POST rewind
                    // owntracks-last.json or re-enter history; accept with 200
                    // so the app does not queue and retry-storm. Unparseable
                    // or empty bodies (fragmented POSTs) never touch the
                    // stored fix — writing them would truncate it.
                    let incoming = serde_json::from_str::<serde_json::Value>(&body)
                        .ok()
                        .and_then(|v| fix_from_owntracks_value(&v));
                    let stored_tst = std::fs::read_to_string(self.home.join("owntracks-last.json"))
                        .ok()
                        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                        .and_then(|v| fix_from_owntracks_value(&v))
                        .and_then(|f| f.tst_epoch);
                    let stale = phonekit_domain::is_stale_fix(
                        stored_tst,
                        incoming.as_ref().and_then(|f| f.tst_epoch),
                    );
                    if let Some(fix) = incoming.filter(|_| !stale) {
                        match std::fs::write(self.home.join("owntracks-last.json"), &body) {
                            Err(e) => respond(
                                &mut stream,
                                500,
                                "Internal Server Error",
                                "text/plain",
                                &format!("write owntracks: {e}"),
                            ),
                            Ok(()) => {
                                // Persistent store: every accepted fix goes to
                                // the SQLite outbox (pushed to the Mac when
                                // reachable); the JSONL keeps only the
                                // jitter-deduped tail for the page.
                                location_store::record_location(
                                    &fix,
                                    phonekit_domain::location_record::LocationSource::OwnTracks,
                                );
                                let cfg = self.config();
                                let ingest = phonekit_domain::services::OwnTracksIngest::new(
                                    self.history.clone(),
                                );
                                match ingest.ingest(&fix, &cfg) {
                                    Ok(outcome) => {
                                        for alert in &outcome.alerts {
                                            let _ = write_alert(alert.kind, &alert.detail);
                                            append_audit(alert.kind, &alert.detail);
                                        }
                                        respond(&mut stream, 200, "OK", "text/plain", "ok");
                                    }
                                    Err(e) => respond(
                                        &mut stream,
                                        500,
                                        "Internal Server Error",
                                        "text/plain",
                                        &e.to_string(),
                                    ),
                                }
                            }
                        }
                    } else {
                        respond(&mut stream, 200, "OK", "text/plain", "ok");
                    }
                } else {
                    respond(
                        &mut stream,
                        405,
                        "Method Not Allowed",
                        "text/plain",
                        "POST only",
                    );
                }
            } else if path == "/hook/checkin" {
                if method == "POST" {
                    let ts = timestamp().unwrap_or_default();
                    let content = phonekit_domain::render_checkin_md(
                        &ts,
                        body.trim(),
                        latest_location().as_ref(),
                    );
                    let dir = notes_dir().join("checkins");
                    let result = std::fs::create_dir_all(&dir).and_then(|()| {
                        std::fs::write(dir.join(phonekit_domain::checkin_filename(&ts)), content)
                    });
                    match result {
                        Ok(()) => {
                            append_audit("checkin", body.trim());
                            respond(&mut stream, 200, "OK", "text/plain", "check-in saved")
                        }
                        Err(e) => respond(
                            &mut stream,
                            500,
                            "Internal Server Error",
                            "text/plain",
                            &e.to_string(),
                        ),
                    }
                } else {
                    respond(
                        &mut stream,
                        405,
                        "Method Not Allowed",
                        "text/plain",
                        "POST only",
                    );
                }
            } else if path == "/hook/clip" {
                if method == "POST" {
                    match clipboard_set(body.trim()) {
                        Ok(()) => {
                            append_audit("hook-clip", body.trim());
                            respond(&mut stream, 200, "OK", "text/plain", "clipboard set")
                        }
                        Err(e) => respond(
                            &mut stream,
                            500,
                            "Internal Server Error",
                            "text/plain",
                            &e.to_string(),
                        ),
                    }
                } else {
                    respond(
                        &mut stream,
                        405,
                        "Method Not Allowed",
                        "text/plain",
                        "POST only",
                    );
                }
            } else if path == "/hook/battery" {
                match self.battery.read() {
                    Ok(reading) => respond(
                        &mut stream,
                        200,
                        "OK",
                        "application/json",
                        &phonekit_domain::render_battery_json(&reading),
                    ),
                    Err(e) => respond(
                        &mut stream,
                        500,
                        "Internal Server Error",
                        "text/plain",
                        &e.to_string(),
                    ),
                }
            } else if path == "/hook/sync" {
                if method == "POST" {
                    // Detached: an incremental push can still take a while over
                    // cellular and must not block the single-threaded loop.
                    append_audit("hook-sync", "started");
                    std::thread::spawn(|| {
                        let _ = sync_all_now();
                    });
                    respond(&mut stream, 202, "Accepted", "text/plain", "sync started");
                } else {
                    respond(
                        &mut stream,
                        405,
                        "Method Not Allowed",
                        "text/plain",
                        "POST only",
                    );
                }
            } else if path == "/gallery" {
                let entries = gallery_entries();
                let html = phonekit_domain::render_gallery_html(&entries);
                // Warm the thumb cache in the background while the browser
                // requests individual thumbs (each is also generated on miss).
                std::thread::spawn(move || {
                    for rel in &entries {
                        let _ = thumb_bytes(rel);
                    }
                });
                respond(&mut stream, 200, "OK", "text/html; charset=utf-8", &html);
            } else if path.starts_with("/tile/") {
                let parts: Vec<&str> = path.split('/').collect();
                let parsed = if parts.len() == 5 {
                    let y = parts[4].strip_suffix(".png").unwrap_or(parts[4]);
                    match (
                        parts[2].parse::<u32>(),
                        parts[3].parse::<u32>(),
                        y.parse::<u32>(),
                    ) {
                        (Ok(z), Ok(x), Ok(yy)) if phonekit_domain::valid_tile(z, x, yy) => {
                            Some((z, x, yy))
                        }
                        _ => None,
                    }
                } else {
                    None
                };
                match parsed
                    .and_then(|(z, x, y)| tile_data(z, x, y, self.config().tile_fetch_enabled))
                {
                    Some((bytes, ct)) => {
                        respond_bytes(&mut stream, 200, "OK", ct, &bytes, "public, max-age=86400")
                    }
                    None => respond(
                        &mut stream,
                        404,
                        "Not Found",
                        "text/plain",
                        "tile not found",
                    ),
                }
            } else if let Some(rel) = path.strip_prefix("/thumb/") {
                let rel_owned = rel.replace("%20", " ");
                match thumb_bytes(&rel_owned) {
                    Some(bytes) => respond_bytes(
                        &mut stream,
                        200,
                        "OK",
                        "image/jpeg",
                        &bytes,
                        "public, max-age=86400",
                    ),
                    None => respond(&mut stream, 404, "Not Found", "text/plain", "not found"),
                }
            } else if let Some(rel) = path.strip_prefix("/img/") {
                let rel_owned = rel.replace("%20", " ");
                match dcim_file(&rel_owned).and_then(|p| std::fs::read(&p).ok()) {
                    Some(bytes) => {
                        let ct = if rel_owned.to_ascii_lowercase().ends_with(".png") {
                            "image/png"
                        } else {
                            "image/jpeg"
                        };
                        respond_bytes(&mut stream, 200, "OK", ct, &bytes, "public, max-age=86400");
                    }
                    None => respond(&mut stream, 404, "Not Found", "text/plain", "not found"),
                }
            } else if path == "/location.json" {
                match latest_location() {
                    Some(fix) => respond(
                        &mut stream,
                        200,
                        "OK",
                        "application/json",
                        &phonekit_domain::render_location_json(&fix),
                    ),
                    None => respond(
                        &mut stream,
                        404,
                        "Not Found",
                        "application/json",
                        "{\"error\":\"no gps logger data\"}",
                    ),
                }
            } else if path == "/settings" && method == "POST" {
                let fields = phonekit_domain::parse_form(&body);
                let cfg = phonekit_domain::services::apply_settings_form(&self.config(), &fields);
                match self.config.save(&cfg) {
                    Ok(()) => {
                        append_audit("settings", "saved");
                        let html = phonekit_domain::render_settings_html(&cfg, true);
                        respond(&mut stream, 200, "OK", "text/html; charset=utf-8", &html);
                    }
                    Err(e) => respond(
                        &mut stream,
                        500,
                        "Internal Server Error",
                        "text/plain",
                        &e.to_string(),
                    ),
                }
            } else if path == "/settings" {
                let mut cfg = self.config();
                if cfg.device_name.is_none() {
                    cfg.device_name = Some(device_name());
                }
                let html = phonekit_domain::render_settings_html(&cfg, false);
                respond(&mut stream, 200, "OK", "text/html; charset=utf-8", &html);
            } else if path == "/map" {
                let html = phonekit_domain::render_interactive_map_html(latest_location().as_ref());
                respond(&mut stream, 200, "OK", "text/html; charset=utf-8", &html);
            } else if path == "/status.json" {
                let json = phonekit_domain::render_status_json(&self.status_report());
                respond(&mut stream, 200, "OK", "application/json", &json);
            } else if path == "/" || path == "/notes" || path == "/notes/" {
                let html = phonekit_domain::render_status_html(&self.status_report());
                respond(&mut stream, 200, "OK", "text/html; charset=utf-8", &html);
            } else if let Some(rel) = path.strip_prefix("/notes/") {
                let rel_owned = rel.replace("%20", " ");
                match render_note(&rel_owned) {
                    Some(html) => {
                        respond(&mut stream, 200, "OK", "text/html; charset=utf-8", &html)
                    }
                    None => respond(&mut stream, 404, "Not Found", "text/plain", "not found"),
                }
            } else {
                respond(&mut stream, 404, "Not Found", "text/plain", "not found");
            }
        }
    }
}
