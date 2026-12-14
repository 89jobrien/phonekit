# phonekit-infra

Infrastructure adapters for [phonekit](https://github.com/89jobrien/phonekit):
Termux/Android system integration behind the domain ports. Part of the
phonekit workspace; see the repo root README for the overall project.

Depends on `phonekit-domain` (ports and domain types) — never the
reverse. Everything here is an adapter: external processes, files,
network, and HTTP live in this crate and nowhere else.

## What's here

Currently in `src/lib.rs` (per-system split in progress, ticket #5):

- Termux probes: `TermuxBatteryProbe` (implements `BatteryProbe`),
  clipboard get/set with file-store fallback
- Photo sync: `RsyncPhotoSync` (implements `PhotoSync`, rsync over
  tailnet SSH)
- HTTP server (`serve`): status page, gallery/thumbnails, interactive
  map and tile proxy (disk cache → `.mbtiles` packs → server-side
  fetch), OwnTracks ingest, check-ins, settings page, hook endpoints
  (clip/battery/sync)
- Config persistence: `~/.phonekit.toml` with legacy
  `~/.phonekit.conf` fallback
- Location sources: OwnTracks files, GPS Logger GPX tails, and
  Termux:API polls; SQLite location store (`src/location_store.rs`:
  shared schema, outbox, Mac `/events` push); history loading
- Ops: EXIF extraction (kamadak-exif), blake3 dedupe hashing, QR PNG
  generation, git bundle backups, log shipping, bandwidth test,
  storage reports, log rotation

Stub modules already in place: `src/http/mod.rs` (HttpServer extraction,
ticket #3) and `src/config_store/mod.rs` (`FileConfigStore` with visible
TOML parse errors, ticket #6).

## Design & tests

- Design: `docs/designs/2026-12-12-hexagonal-completion-design.md`
- Conformance suites for the existing ports live in
  `tests/conformance_battery_probe.rs` and
  `tests/conformance_photo_sync.rs` (fake-first; live arms are
  `#[ignore]`d pending constructor injection, ticket #11)
