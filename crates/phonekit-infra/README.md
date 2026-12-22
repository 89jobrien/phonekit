# phonekit-infra

Infrastructure adapters for [phonekit](https://github.com/89jobrien/phonekit):
Termux/Android system integration behind the domain ports. Part of the
phonekit workspace; see the repo root README for the overall project.

Depends on `phonekit-domain` (ports and domain types) — never the
reverse. Everything here is an adapter: external processes, files,
network, and HTTP live in this crate and nowhere else.

## What's here

One module per external system (`src/lib.rs` keeps shared helpers and
re-exports):

| Module              | Contents                                                                                                      |
| ------------------- | ------------------------------------------------------------------------------------------------------------- |
| `bringup.rs`        | `phonekit up`: wake-lock, runsvdir, `sv up`, `/healthz` verification                                          |
| `config_store/`     | `FileConfigStore`: `~/.phonekit.toml`, legacy `.conf` fallback, atomic saves                                  |
| `dotfiles/`         | `Dotfiles`: snapshot manifest/paths, observe, apply, export, age secrets; `bootstrap` wrappers                |
| `exif/`             | EXIF dates and dimensions from images (kamadak-exif)                                                          |
| `fs/`               | scans, appends, blake3 hashing, quarantine moves, rotation, audit log                                         |
| `http/`             | `HttpServer`: status page, gallery/thumbnails, map + tile proxy, OwnTracks ingest, check-ins, settings, hooks |
| `location/`         | OwnTracks/GPX/Termux location sources; history file access                                                    |
| `location_store.rs` | SQLite store: shared schema, phone outbox, Mac `/events` push                                                 |
| `ops/`              | git bundle backups, log shipping, bandwidth test, QR PNG, storage rows, network addresses                     |
| `rsync/`            | `RsyncPhotoSync`: rsync over tailnet SSH to the Mac                                                           |
| `status/`           | live probes (battery, disk, uptime, services, Syncthing, tails)                                               |
| `termux/`           | battery probe, clipboard (file-store fallback), Termux:API location                                           |
| `tiles/`            | mbtiles packs, disk cache, tile fetch from OSM, content-type sniffing                                         |

## How adapters behave

Each adapter shells out to Termux/Unix binaries (`pkg`, `sv`, `rsync`,
`ssh`, `age`, `git`, `termux-*`) or touches files under `$HOME`/`$PREFIX`;
nothing here holds business rules. Missing binaries degrade instead of
crashing (a probe returns `None`/`Err` and the page renders what it has),
which is what lets the same binary run on a Mac for development.

`Dotfiles` copies files atomically (temp + rename) and never symlinks:
phonekit rewrites `~/.phonekit.toml` by rename, which would silently
detach a symlink. Apply is convergent-only: it never deletes files, and
every entry point supports a dry run.

Designs: `docs/designs/` in the workspace root.
