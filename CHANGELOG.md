# Changelog

All notable changes to the phonekit workspace crates are documented here.

## [0.2.0] - 2026-12-16

### Added

- `phonekit up`: one-subcommand revive (wake-lock, runsvdir supervision,
  `sv up` watch+serve with direct-spawn fallback, `/healthz` verify).
- Mac mirror server (`phonekit-mac ingest`, :8401) phone-page parity:
  `/map`, `/gallery`, `/thumb`, `/img`, `/settings`, `/notes`,
  `/hook/checkin`, `/hook/clip`, `/hook/battery`, `/hook/sync`, backed by
  the Syncthing photo/notes mirrors and the Mac config store.
- phonekit-infra: `bringup` module, constructor-injected hot-path
  adapters, per-system adapter modules, `render_note_at` export.
- Shared SQLite location store: Mac canonical DB, phone outbox pushed
  via `POST /events`, CoreLocation drop-file ingest on the Mac.

### Changed

- Workspace restructured into hexagonal crates (`phonekit-domain`
  zero-dependency, `phonekit-infra` adapters, `phonekit` composition
  root, `phonekit-mac` companion).
- Mac companion prefers direct tailnet access to the phone page
  (SSH tunnel via `tailscale nc` as backup) and exposes ingest on the
  tailnet via `tailscale serve --tcp=8401`.
