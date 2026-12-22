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

| Module              | Contents                                                                                                                |
| ------------------- | ----------------------------------------------------------------------------------------------------------------------- |
| `bringup.rs`        | `phonekit up` planner + executor (wake-lock, runsvdir, `sv up`, healthz)                                                |
| `config_store/`     | `FileConfigStore` (`ConfigStore`): `~/.phonekit.toml`, legacy `.conf` fallback, atomic saves                            |
| `dotfiles/`         | `Dotfiles`: snapshot manifest/paths load, observe, apply, export, secrets; `bootstrap` wrappers                         |
| `exif/`             | `KamadakExifExtractor` (`ExifExtractor`)                                                                                |
| `fs/`               | scan, append, hashing, quarantine, rotation, audit; `FilesystemScanner` (`DirectoryScanner`)                            |
| `http/`             | `HttpServer` (`serve`): status page, gallery/thumbnails, map + tile proxy, OwnTracks ingest, check-ins, settings, hooks |
| `location/`         | OwnTracks/GPX/Termux location sources; `FileLocationHistory` (`LocationHistory`)                                        |
| `location_store.rs` | SQLite store: shared schema, phone outbox, Mac `/events` push                                                           |
| `ops/`              | git bundle backups, log shipping, bandwidth test, QR PNG, storage rows, network addresses                               |
| `rsync/`            | `RsyncPhotoSync` (`PhotoSync`): rsync over tailnet SSH to the Mac                                                       |
| `status/`           | probe collection; `TermuxStatusSource` (`StatusSource`)                                                                 |
| `termux/`           | `TermuxBatteryProbe` (`BatteryProbe`), clipboard (file-store fallback), Termux:API location                             |
| `tiles/`            | mbtiles packs, disk cache, tile fetch, content-type sniffing                                                            |

## Design & tests

- Designs: `docs/designs/2026-12-12-hexagonal-completion-design.md`,
  `docs/designs/2026-12-16-phone-dotfiles-design.md`
- Conformance suites for the ports live in `tests/conformance_battery_probe.rs`
  and `tests/conformance_photo_sync.rs` (fake-first; live arms are `#[ignore]`d)
- `dotfiles/` tests cover manifest/paths parsing, observe states, denylist
  matching, atomic copy, apply, snapshot export + review gate, and the
  `dotfiles-seed/` fixture parsing
