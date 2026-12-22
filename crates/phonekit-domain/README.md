# phonekit-domain

Domain layer for [phonekit](https://github.com/89jobrien/phonekit): pure
business logic and port traits. Part of the phonekit workspace; see the
repo root README for the overall project.

## Dependency rule

This crate depends on **no external crates and no infrastructure** — std
only. Adapters in `phonekit-infra` implement the ports declared here;
the `phonekit` binary wires them together. Dependencies point inward.

## What's here

`src/lib.rs` is re-exports plus `PhonekitError`; logic lives in per-concern
modules:

- `watch/` — photo watch state machine (`WatchState`, `run_once`,
  `Snapshot`, `newer_than`): polling-based quiet-period sync decisions
  for Android FUSE storage
- `battery/` — readings, alerts, duty cycling, battery-line formatting
- `location/` — GPX/OwnTracks/Termux:API parsing (incl. ISO-8601 → epoch),
  trip odometer, geofence transitions, 100 ft duplicate suppression
- `config/` — `PhonekitConfig`, validation (`valid_quiet_secs`,
  `valid_geofence`)
- `render/` — status/gallery/settings/map rendering and form parsing
  (pure string functions)
- `location_record.rs` — shared SQLite schema contract and
  `LocationRecord`

Ports (`src/ports/mod.rs`): `BatteryProbe`, `PhotoSync`, `ConfigStore`,
`DirectoryScanner`, `ExifExtractor`, `LocationHistory`, `StatusSource`.

Services (`src/services/`): dedupe quarantine policy, photo rename
planning, index entries, battery poll, settings-form updates, status
assembly (`status.rs`), `OwnTracksIngest`, and the dotfiles bootstrap
planner (`dotfiles.rs`: `plan_bootstrap`, `summarize_drift`,
`review_gate_lines`).

## Design & tests

- Designs: `docs/designs/2026-12-12-hexagonal-completion-design.md`,
  `docs/designs/2026-12-16-phone-dotfiles-design.md`
- Unit tests live inline per module; property tests are in
  `tests/property.rs`; Kani proof harnesses in `src/kani_proofs.rs`
