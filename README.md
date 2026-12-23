# phonekit

A tailnet toolkit for a phone that lives on the road full-time: a Rust daemon + CLI that
runs in Termux on Android, plus a macOS companion for operating it. Built for
a Galaxy S25 living in an RV — status page with map, photo pipeline, location
logging, and everything reachable over Tailscale.

## Architecture

```mermaid
flowchart LR
  subgraph Phone["Phone · Termux"]
    CLI["phonekit CLI<br/>composition root"]
    SERVE["HTTP server<br/>phone :8399"]
    WATCH["Watch loop<br/>DCIM · battery · GPS"]
    DOMAIN["phonekit-domain<br/>ports + pure rules"]
    INFRA["phonekit-infra<br/>adapters"]
    OUTBOX[("Phone outbox<br/>~/phonekit.db")]
    CLI --> SERVE
    CLI --> WATCH
    SERVE --> DOMAIN
    WATCH --> INFRA
    INFRA --> OUTBOX
    INFRA -. "implements ports" .-> DOMAIN
  end

  subgraph Mac["Mac"]
    INGEST["Mac ingest<br/>:8401 /events"]
    COMPANION["phonekit-mac<br/>mirror · doctor · deploy"]
    STORE[("Mac store<br/>canonical SQLite")]
    INGEST --> STORE
    STORE --> COMPANION
  end

  OUTBOX -- "POST /events" --> INGEST
  COMPANION -- "tailnet SSH / nc" --> SERVE
  COMPANION -- "cross-compile + deploy" --> CLI
```

The two SQLite databases have a single writer each and are never
Syncthing-synced: phone location rows are pushed to the Mac's `/events`
endpoint and marked synced only after a 200. The Mac mirror keeps serving
last-known state when Termux is killed.

## Crates

| Crate                                   | Runs on          | What it does                                                                       |
| --------------------------------------- | ---------------- | ---------------------------------------------------------------------------------- |
| `phonekit`                              | Android (Termux) | Daemon + CLI: status page, photo watcher, location, gallery, hooks                 |
| `phonekit-mac` (`crates/phonekit-mac/`) | macOS            | Companion: doctor, tunnel supervisor, thumbnail pre-generation, deploy/smoke/check |

Workspace layout (hexagonal): `crates/phonekit-domain` is pure logic +
port traits with zero external dependencies, `crates/phonekit-infra`
holds the adapters (Termux probes, rsync, HTTP server, config store),
`crates/phonekit` is the composition-root binary, and
`crates/phonekit-mac` is the macOS companion. Outstanding SOLID/testing
work items are stubbed as TODO comments in each crate (search `TODO(solid`
and `TODO(testing`); fuzz targets live in `fuzz/` (excluded from the
workspace, nightly `cargo-fuzz` only).

## Features

- **Status page** (`phonekit serve`): battery/disk/uptime/services/Syncthing
  state, location + age, odometer, driving detection, battery sparkline,
  notes rendering, photo gallery with server-side thumbnails, interactive
  map. Hooks: clipboard set, battery JSON, sync-now, check-ins, OwnTracks ingest.
- **Photo pipeline**: watch DCIM → rsync new files to the Mac; EXIF index
  (`index-photos`), blake3 dedupe report + quarantine, EXIF-date renaming.
- **Location**: OwnTracks HTTP posts, GPS Logger GPX exports, and
  Termux:API polls, Mac-side ingest mirror, history with 100 ft dedupe,
  trip odometer, geofence arrival/departure alerts, geo-stamped check-ins
  into the synced notes vault.
- **Tiles**: disk cache → local `.mbtiles` packs → server-side fetch, so
  browsers only ever talk to the phone over the tailnet.
- **Ops**: hourly battery/netinfo logs with low-battery duty cycling, storage
  reports, QR generation, git bundle backups, log shipping, bandwidth tests,
  audit log of actions.
- **Settings page** (`/settings`) backed by `~/.phonekit.toml` (legacy
  `~/.phonekit.conf` fallback).
- **Dotfiles bootstrap**: whole-home snapshot restore (packages, configs,
  repos, keys, services, boot) from a private repo via
  `phonekit-mac provision` / `phonekit bootstrap`.

## Requirements

- Android phone with Termux (`pkg install openssh curl rsync git`; `age` for
  dotfiles secrets). Building **on** the phone is not supported: Termux's
  packaged rustc (1.100.1) cannot compile build-script/proc-macro crates.
- Tailscale on phone + Mac (the page binds the phone's tailnet IP)
- macOS to cross-compile with the Android NDK and run `phonekit-mac`

## Quickstart (phone)

The binary is cross-compiled on the Mac (see AGENTS.md for the recipe) and
installed to `$PREFIX/bin/phonekit`:

```sh
# on the Mac: cross-compile, push, install, restart units
phonekit-mac deploy
# on the phone: run under termux-services (runsv)
phonekit up
```

Fresh-device restore: `phonekit-mac provision` pushes the private dotfiles
repo + secrets, installs the cross-compiled binary, and bootstraps the
phone; `bootstrap.sh` in that repo is the on-phone fallback and
`dotfiles-seed/termux-setup.nu` the first-contact Termux bring-up (packages,
SSH access, wake-lock, service units, boot script). See
`dotfiles-seed/README.md`.

## Quickstart (Mac)

```sh
cargo install phonekit-mac   # or build from crates/phonekit-mac/ in this repo
rustup target add aarch64-linux-android   # NDK r26+ under ~/Library/Android/sdk/ndk
phonekit-mac doctor          # verifies tailscaled, tunnel, page, cron
phonekit-mac tunnel          # self-healing SSH tunnel localhost:8399 -> phone
```

## Configuration

Phone — `~/.phonekit.toml` (edits apply live for the page, watch restart
for `watch_quiet_secs`; legacy `~/.phonekit.conf` key=value still read as
fallback when no TOML file exists):

```toml
device_name = "My Phone"
watch_quiet_secs = 60
tile_fetch_enabled = true
mac_host = "user@mac.example"
serve_addr = "127.0.0.1:8399"

[geofence]
lat = 34.5
lon = -79.3
radius_m = 1000
```

| Key                                                   | Default                             |
| ----------------------------------------------------- | ----------------------------------- |
| `device_name`                                         | `Joseph's Galaxy S25`               |
| `watch_quiet_secs`                                    | `60` (clamped 5–3600)               |
| `tile_fetch_enabled`                                  | `true`                              |
| `mac_host`                                            | `user@mac.example`                  |
| `mac_key`                                             | Termux SSH key path                 |
| `mac_backup_dir`                                      | `/path/to/mac-backup`               |
| `serve_addr`                                          | `127.0.0.1:8399` (phone tailnet IP) |
| `geofence_lat` / `geofence_lon` / `geofence_radius_m` | unset (off) / `500`                 |

Mac — `~/.swiftbar/phonekit.conf`: `map_provider=apple|google|both|none`,
`phone_ip`, `phone_port` (tunnel target).

## Development

```sh
phonekit-mac check     # fmt + test + clippy for both crates (Mac)
phonekit-mac deploy    # cross-compile on Mac, install to phone, phonekit up
phonekit-mac provision # push dotfiles + secrets to a fresh phone, bootstrap, verify
phonekit-mac smoke     # live checks against the running page
phonekit-mac locate    # record the Mac's own location into the store
phonekit-mac ingest    # Mac-side receiver + mirror pages (127.0.0.1:8401)
```

## License

Dual-licensed under MIT or Apache-2.0. See `LICENSE-MIT` and `LICENSE-APACHE`.
