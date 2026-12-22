# Architecture

How phonekit is put together: what each crate owns, how the phone and Mac sides
talk, where data lives, and why the load-bearing decisions were made. Grounded in
the code at `develop`; design rationale lives in `docs/designs/`.

## Workspace layout

| Crate                    | Runs on         | Owns                                                                        |
| ------------------------ | --------------- | --------------------------------------------------------------------------- |
| `crates/phonekit-domain` | anywhere (pure) | Business rules, port traits, rendering. Std only, zero external deps.       |
| `crates/phonekit-infra`  | phone (Termux)  | Every side effect: processes, files, network, HTTP. Implements the ports.   |
| `crates/phonekit`        | phone (Termux)  | Composition root: wires domain services to infra adapters, dispatches CLI.  |
| `crates/phonekit-mac`    | macOS           | Operator companion: deploy, provision, doctor, tunnel, pregen, ingest, etc. |

Dependency direction is strictly inward:
`phonekit` → `phonekit-infra` → `phonekit-domain`, and `phonekit-mac` →
`phonekit-infra`/`phonekit-domain`. The domain never depends on anything.

## Runtime topology

Phone (Termux, Galaxy S25):

- `phonekit-watch` and `phonekit-serve` are runit units in
  `$PREFIX/var/service`, supervised by termux-services (`runsvdir`).
- `~/.termux/boot/phonekit.sh` (Termux:Boot) takes a wake-lock and starts a
  detached `runsvdir` after a reboot.
- `phonekit serve` binds `serve_addr` from `~/.phonekit.toml` (the tailnet IP;
  default `127.0.0.1:8399` in `http::serve_addr`). Nothing binds publicly: the
  page is only reachable over the tailnet.
- Samsung's battery management freezes the Termux uid when backgrounded;
  `phonekit up` (`bringup::bring_up`) revives wake-lock, supervision, units and
  verifies `/healthz` in one step.

Mac (macOS):

- `phonekit-mac` reaches the phone over the tailnet, direct HTTP first and the
  self-healing SSH tunnel (`8399`) only as a backup.
- Its own `ingest` receiver listens on `127.0.0.1:8401`, exposed on the tailnet
  by `tailscale serve --tcp=8401`, and keeps the canonical SQLite store.

## Data flows

Photos:

1. `phonekit watch` polls DCIM (`WatchState`/`run_once`), syncs files that stayed
   quiet for the quiet period via `RsyncPhotoSync` (rsync over tailnet SSH).
2. The Mac mirror under `~/.tailscale/data/phone-photos` feeds `pregen`
   (thumbnail cache) and the gallery pages.
3. EXIF indexing, blake3 dedupe/quarantine, and EXIF-date renaming run on demand
   from the phone CLI.

Location:

1. Sources: OwnTracks HTTP posts, GPS Logger GPX exports (Syncthing), Termux:API
   polls. Parsed in `phonekit-domain::location`.
2. Every accepted fix goes to the phone's SQLite outbox (`location_store`), which
   pushes rows to the Mac's `/events` endpoint when reachable.
3. The Mac store is canonical (single-writer, never Syncthing-synced); both sides
   serve the same status/map/location pages.

HTTP surface (`phonekit-infra::http::HttpServer`):

- Read-only pages: `/`, `/notes`, `/status.json`, `/map`, `/gallery`, `/thumb/*`,
  `/img/*`, `/tile/*`, `/location.json`, `/settings`.
- Mutating hooks, POST-only: `/owntracks`, `/hook/checkin`, `/hook/clip`,
  `/hook/sync`, `/settings`. (`/hook/battery` and `/healthz` answer any method
  today; tightening them is tracked as a TODO in `http/mod.rs`.)

Dotfiles:

1. `phonekit dotfiles export` walks `$HOME` minus the manifest denylist, writes
   the snapshot plus a generated `paths.toml` (mode, sha256, size), refreshes
   `packages.txt`, re-encrypts `secrets.age`, and prints review-gate lines for
   new or gone paths.
2. The private repo `89jobrien/phone-dotfiles` holds the result (the wiki for
   this project lives at `.kgx/wiki/`).
3. `phonekit-mac provision` (or on-phone `bootstrap.sh`) restores it:
   cross-compile, push, secrets, converge, `phonekit up`, doctor.

## Storage on the phone

Under `$HOME` unless noted:

| Path                                                           | Contents                                                   |
| -------------------------------------------------------------- | ---------------------------------------------------------- |
| `.phonekit.toml`                                               | Config (`serve_addr`, `mac_host`, geofence, quiet period). |
| `phonekit.db`                                                  | Location outbox (SQLite).                                  |
| `owntracks-last.json`, `owntracks-history.jsonl`               | Latest fix + deduped tail.                                 |
| `battery.log`, `netinfo.log`, `photo-index.jsonl`, `audit.log` | Append-only logs, rotated by `phonekit clean`.             |
| `thumb-cache/`, `tile-cache/`                                  | Regenerable caches.                                        |
| `phonekit-watch.log`, `phonekit-serve.log`                     | Detached service output.                                   |
| `$PREFIX/var/service/phonekit-{watch,serve}/`                  | runit units.                                               |
| `$PREFIX/etc/ssh/ssh_host_*`                                   | sshd host keys.                                            |

## Key decisions

- Polling over inotify: Android FUSE storage does not deliver reliable inotify
  events, so the watcher snapshots and compares.
- SQLite single-writer, never synced: the Mac holds the canonical store; the
  phone keeps an outbox. Syncing SQLite files over Syncthing corrupts them.
- Tailnet bind only: no public listener; Tailscale is the zero-trust layer.
- Stale-replay guard: OwnTracks republishes cached fixes verbatim; the handler
  never lets an older `tst` rewind the stored fix.
- Pure planner + thin adapter: rules (`plan_up`, `plan_bootstrap`) are pure
  functions over observed state; `phonekit-infra` executes effects. Ports are
  added only with a consuming service.
- Copy, never symlink, for live config: phonekit rewrites `~/.phonekit.toml` by
  rename, which would detach a symlink.
- Convergent-only apply: bootstrap restores and reports drift; it never deletes
  live files.
- Cross-compile on the Mac: Termux's packaged rustc cannot build phonekit
  (proc-macro/build-script crates fail), so CI and the Mac produce the binary
  for `aarch64-linux-android`; the phone only runs it.

## Failure modes and guards

- Termux uid frozen → `phonekit up` / wake-lock / Termux:Boot.
- Stale or frozen GPS → freshness shown on the page, `doctor` flags stale
  location, mirror pages keep last-known state.
- sshd lockout from a bad `authorized_keys` → operator-owned files are never
  seeded by dotfiles; export-before-apply is mandatory.
- Config parse errors → `FileConfigStore` returns the error instead of silently
  falling back to defaults.

## Further reading

- `docs/designs/2026-12-12-hexagonal-completion-design.md`
- `docs/designs/2026-12-16-phone-dotfiles-design.md`
- `.kgx/wiki/` (tracked context graph wiki: `topic/phone-dotfiles-bootstrap.md`,
  `entity/provision.md`, and the per-document summaries)
