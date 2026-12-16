# AGENTS.md

Tailnet toolkit for a phone in an RV: Rust daemon/CLI for Termux on Android
(Galaxy S25) plus a macOS companion. Hexagonal workspace, edition 2021
(TODO: bump to 2024).

## Layout

- `crates/phonekit-domain` — pure logic + ports. **Zero external deps by
  design** (`Cargo.toml` dependency section is intentionally empty): no
  serde, no chrono, no rusqlite. Hand-rolled parsers live here
  (`parse_iso8601_epoch`, `parse_termux_location`, `parse_last_gpx_point`)
  with unit tests next to them. Don't add crates here.
- `crates/phonekit-infra` — adapters: Termux probes, HTTP server, rsync,
  config store, tile store, SQLite location store.
- `crates/phonekit` — composition-root binary (wiring + CLI dispatch only).
- `crates/phonekit-mac` — macOS companion: `doctor`, `tunnel`, `ingest`,
  `locate`, `pregen`, `deploy`, `smoke`, `check`, `swiftbar`.
- Outstanding rework is stubbed as `TODO(solid…` / `TODO(testing…`
  comments; grep them before starting structural work. Designs in `docs/designs/`.

## Verify

- Local `cargo` build/check/test/clippy are blocked here by policy; CI
  (`.github/workflows/ci.yml`: fmt → clippy `-D warnings` → nextest) is the
  gate. The only allowed local gate is `taskit check fmt`.
- Installing the Mac binary: `taskit install --path crates/phonekit-mac`
  (raw `cargo install` is denied).
- CI runs on pushes to `main`/`develop` and PRs. Branch flow:
  `develop` → `staging` → auto-merge to `main` once checks pass. Never
  commit directly to `staging` or `main`; they only receive promotions.

## Location data (hard-earned)

- **Single-writer SQLite, never Syncthing-synced** (SQLite locking over
  synced filesystems corrupts). Mac holds the canonical DB at
  `~/.tailscale/phonekit-mac/phonekit.db`; the phone keeps an outbox at
  `~/phonekit.db` and pushes rows via `POST /events` to the Mac.
- Schema contract + `LocationRecord` types: `phonekit-domain/src/location_record.rs`
  (`SCHEMA_SQL`). rusqlite adapter + outbox push: `phonekit-infra/src/location_store.rs`.
- Mac ingest daemon runs under launchd `com.phonekit.mac-ingest`; tailnet
  exposure is raw TCP: `tailscale serve --tcp=8401 tcp://127.0.0.1:8401`.
  HTTP serve routes by Host header and 404s the bare tailnet IP.
- Trip miles are per-device (phone and Mac travel together; max wins)
  and exclude `ipgeo` rows (city-level, can be hundreds of miles off).
- Legacy JSONL (`owntracks-history.jsonl`, `owntracks-last.json`) is
  imported into the DB at startup; the phone still writes it for the page.
- OwnTracks on Android replays its cached fix (same `tst`, frozen `batt`;
  `m` is its monitoring-mode field, not fix freshness). Handlers must keep
  rejecting stale replays; never "fix" this by accepting any POST (it
  rewinds/truncates the stored fix).
- GPS Logger GPX files are meant to arrive via Syncthing into
  `~/.tailscale/data/gps-logger` (folder created; pairing not yet set up).
- Mac background location: TCC denies CoreLocation when phonekit-mac is
  the parent process, so a separate LaunchAgent
  (`com.phonekit.mac-corelocation`) runs CoreLocationCLI directly and
  drops `mac-corelocation.json`, which ingest reads (fresh <= 15 min).
  Never store the city-level ipgeo fallback in the background track.

## Environment quirks

- `tailscale` on the Mac needs `--socket=$HOME/.tailscale/tailscaled.sock`
  (CLI-only userspace daemon). `*.ts.net` MagicDNS names do NOT resolve on
  the Mac (no GUI app to install the DNS redirect) — use the tailnet IP or
  localhost. SOCKS proxy is `localhost:1055`.
- Phone SSH: `ssh -F ~/.tailscale/config/ssh-phone-config phone`.
- `phonekit-mac` has ONE canonical install: `~/.cargo/bin/phonekit-mac`
  (written by `taskit install`). `~/.local/bin` and `~/.tailscale/bin`
  entries are symlinks to it, and the SwiftBar plugin execs that path
  directly. Never copy the binary to another path: on 2026-12-16 a stale
  copy silently pinned SwiftBar to a pre-fix build that reported the
  phone DOWN while the direct tailnet path was healthy.
- Termux services are supervised by `runsvdir $PREFIX/var/service`
  (termux-services). They die when the Termux uid is killed (Samsung app
  freezer) — keep Termux foregrounded while working remotely, and revive
  with `termux-wake-lock` + `runsvdir ../usr/var/service &`.
- `termux-location` needs the Termux:API app from F-Droid; the Play-Store
  "stub" build only prints "not yet available on Google Play".
- Building phonekit on the phone is BROKEN with Termux's packaged
  rustc (1.100.1): every build-script/proc-macro crate fails with
  "crate `std` required to be available in rlib format" (reproduced
  with plain serde). No escape hatches: rustup-init panics on
  Android, upstream publishes no rustc/cargo components for
  aarch64-linux-android hosts, and `-Z build-std` hits the same wall.
  Cross-compile on the Mac instead: `rustup target add
aarch64-linux-android`, NDK clang as linker
  (`CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=.../aarch64-linux-android24-clang`,
  plus `CC_`/`AR_aarch64_linux_android`), `cargo build --release
--target aarch64-linux-android -p phonekit`, scp the binary to
  `$PREFIX/bin/phonekit`, then `sv up`. `phonekit-mac deploy` does this
  end-to-end (cross-compile, stop units, push, `phonekit up`).
- Fresh-Termux checklist after a reinstall (the uid changes — update
  `User` in ssh-phone-config; host keys + authorized_keys regenerate):
  create `$PREFIX/var/service/phonekit-{watch,serve}/run`
  (`exec phonekit watch|serve 2>&1`, plus `down` files until the
  binary exists), `~/.phonekit.toml` with
  `serve_addr = "<tailnet-ip>:8399"`, and
  `~/.termux/boot/phonekit.sh` (`termux-wake-lock` + detached
  `runsvdir`) for Termux:Boot persistence.

## Tests

- CI: `cargo nextest run --workspace`. Many integration/property/
  conformance tests are `#[ignore]` stubs with planned cases in their
  module docs — "all ignored" is not coverage. Live tests need the phone.
- Fuzz targets in `fuzz/` are excluded from the workspace and need nightly
  `cargo-fuzz`: `cargo +nightly fuzz run <target> -- -max_total_time=60`.
  Never delete a crashing corpus input; minimise it into a regression.
