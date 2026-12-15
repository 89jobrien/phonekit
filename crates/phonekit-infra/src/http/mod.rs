//! HTTP driving adapter: request parsing + routing + responses.
//!
//! TODO(solid/http-adapter): `serve`/`handle_stream` still live in
//! lib.rs; moving them here is the per-system module split (issue #5).
//! The business rules they used to hold now live in domain services:
//! - `/owntracks` -> `services::OwnTracksIngest` (near-duplicate
//!   suppression, history append policy, geofence transition alerts).
//!   The adapter parses the body, applies the stale-replay guard,
//!   persists the raw last fix, records the SQLite outbox row and
//!   writes the alert/audit lines from the outcome.
//! - `/settings` POST -> `services::apply_settings_form` (pure
//!   config + form -> config). The adapter reads/writes config and
//!   renders the response.
//!
//! Decision (issue #3): gallery ordering/truncation (`gallery_entries`)
//! and tile source precedence cache -> mbtiles -> fetch (`tile_data`)
//! stay adapter configuration in lib.rs, documented at each function;
//! they are meant to be exercised by the binary-spawn integration tests
//! (issue #12) rather than moved into the domain.
