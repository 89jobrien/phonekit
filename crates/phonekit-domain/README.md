# phonekit-domain

Domain layer for [phonekit](https://github.com/89jobrien/phonekit): pure
business logic and port traits. Part of the phonekit workspace; see the
repo root README for the overall project.

## Dependency rule

This crate depends on **no external crates and no infrastructure** — std
only. Adapters in `phonekit-infra` implement the ports declared here;
the `phonekit` binary wires them together. Dependencies point inward.

## What's here

Core logic (currently in `src/lib.rs`, split in progress — see the
`TODO(solid/module-split)` header there):

- Photo watch state machine (`WatchState`, `run_once`) — polling-based
  quiet-period sync decisions for Android FUSE storage
- Battery readings, alerts, and low-battery duty cycling
- Location: GPX/OwnTracks/Termux:API parsing (incl. ISO-8601 → epoch),
  trip odometer, geofence transitions, 100 ft duplicate suppression, and
  the shared SQLite schema contract + `LocationRecord`
  (`src/location_record.rs`)
- Config parsing (`PhonekitConfig`, TOML primary with legacy key=value
  fallback)
- Status/gallery/settings/map rendering (pure string functions)

Ports (`src/ports/mod.rs`):

- Existing: `BatteryProbe`, `PhotoSync`
- Stubbed, landing with their consuming services: `ConfigStore`,
  `DirectoryScanner`, `ExifExtractor`, `LocationHistory`, `StatusSource`
  (see ticket #4)

Services (`src/services/mod.rs`, stub): dedupe quarantine policy,
photo rename planning, OwnTracks ingest, settings-form updates, and
status assembly are being extracted here from the binary crate and the
HTTP adapter (tickets #2/#3).

## Design & tests

- Design: `docs/designs/2026-12-12-hexagonal-completion-design.md`
- Plan: `.ctx/godmode/plans/2026-12-12-hexagonal-completion.md`
  (local, gitignored)
- Unit tests live inline in `src/lib.rs`; property tests are stubbed in
  `tests/property.rs` (ticket #8) and Kani proof harnesses in
  `src/kani_proofs.rs` (ticket #10)
