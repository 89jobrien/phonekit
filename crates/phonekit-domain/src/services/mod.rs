//! Application services: use-case orchestration over the ports.
//!
//! These do not exist yet. Each TODO names the code that currently
//! lives in the wrong layer and should move here (generic over the
//! relevant port, tested with fakes — the WatchState/run_once pair
//! in lib.rs is the pattern to copy).
//!
//! TODO(solid/services): extract, in this order:
//!
//! 1. DedupeService — DCIM-only quarantine policy currently in the
//!    binary crate's `run_dedupe` (crates/phonekit/src/main.rs):
//!    filter duplicate groups to the DCIM prefix, keep one keeper
//!    per hash (shortest path wins, see `quarantine_candidates`),
//!    quarantine the rest. Hashing itself stays in infra behind a
//!    future port; the policy of *which* files move is domain logic.
//! 2. PhotoRenamer — taken-names construction and collision planning
//!    currently in `run_rename_photos` (main.rs). `rename_target` is
//!    already a pure domain function; the rename *plan* (which paths
//!    change, which are skipped for missing EXIF dates) is not.
//! 3. OwnTracksIngest — ingest rules currently inside the HTTP
//!    handler (phonekit-infra `handle_stream`, `/owntracks` arm):
//!    100 ft duplicate suppression (`is_duplicate_fix`), history
//!    append policy, geofence transition -> alert + audit emission.
//!    The HTTP adapter should only translate request/response.
//! 4. SettingsUpdate — form validation currently in the `/settings`
//!    POST arm of `handle_stream`: device_name blank-means-unset,
//!    watch_quiet_secs clamp (already `valid_quiet_secs`), tile
//!    toggle, geofence lat/lon pairing + radius clamp 50..=100_000.
//!    Pure rule: (current config, submitted form) -> new config.
//! 5. StatusAssembler — derivations currently in infra
//!    `gather_status`: location age from epoch, trip miles over
//!    history, driving label. Input becomes a raw StatusSnapshot
//!    from a StatusSource port (see ports stub); output is the
//!    existing `StatusReport`.
//! 6. WatchLoop step — the hourly battery/netinfo logging, alert
//!    comparison and post-sync indexing orchestration currently in
//!    `run_watch` (main.rs). `WatchState::observe` + `run_once`
//!    already cover the sync half; battery duty rules
//!    (`duty_poll_secs`, `duty_skip_logs`, `battery_alert`) are
//!    already pure domain functions awaiting a service to call them.
