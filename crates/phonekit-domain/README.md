# phonekit-domain

Domain layer for [phonekit](https://github.com/89jobrien/phonekit): pure
business logic and port traits. Part of the phonekit workspace; see the
repo root README for the overall project.

## Dependency rule

This crate depends on **no external crates and no infrastructure** — std
only. Adapters in `phonekit-infra` implement the ports declared here;
the `phonekit` binary wires them together. Dependencies point inward.

## What the domain decides

`src/lib.rs` is re-exports plus `PhonekitError`; each concern owns a module:

- `watch/` — the photo watch state machine (`WatchState`, `run_once`,
  `Snapshot`, `newer_than`): polling snapshots of DCIM, a file is handed to
  the sync once it has stopped changing for the quiet period (Android FUSE
  mtimes are unreliable, so polling beats inotify).
- `battery/` — Termux battery JSON parsing, threshold alerts
  (low-battery, charging), duty cycling that skips hourly logs at critical
  charge, and the one-line log format.
- `location/` — GPX tail / OwnTracks / termux-location parsing (incl.
  ISO-8601 → epoch), haversine trip odometer, geofence arrival/departure,
  near-duplicate suppression when stationary (~100 ft), driving label,
  compass, check-in rendering.
- `config/` — `PhonekitConfig` with its validation clamps
  (`valid_quiet_secs`, `valid_geofence`).
- `render/` — every view as a pure string: status page and JSON, gallery,
  settings form, interactive map, battery sparkline, note pages.
- `services/` — use-case orchestration over the ports: status assembly
  (`status.rs`), OwnTracks ingest with dedupe + geofence alerts, photo
  rename planning, index lines, battery poll, settings-form updates, and
  the dotfiles bootstrap planner (`dotfiles.rs`: `plan_bootstrap`,
  `summarize_drift`, `review_gate_lines`).

## Ports

Declared in `src/ports/mod.rs`: `BatteryProbe`, `PhotoSync`, `ConfigStore`,
`DirectoryScanner`, `ExifExtractor`, `LocationHistory`, `StatusSource`.
Adapters implement them; services are generic over them where a decision
needs live state.

## Design

Architecture decisions live in `docs/designs/` in the workspace root
(hexagonal completion, phone dotfiles).
