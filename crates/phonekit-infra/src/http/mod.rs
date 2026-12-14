//! HTTP driving adapter: request parsing + routing + responses.
//!
//! TODO(solid/http-adapter): extract `serve`/`handle_stream` from
//! lib.rs into this module, then strip it down to translation only.
//! Business decisions currently inside the handler move to domain
//! services (phonekit-domain services stub):
//! - `/owntracks`: duplicate suppression, history append policy,
//!   geofence transition -> alert/audit  => services::OwnTracksIngest
//! - `/settings` POST: form validation/clamping/mutation
//!   => services::SettingsUpdate (pure: config + form -> config)
//! - `/hook/sync`, `/hook/checkin`, `/hook/clip`, `/hook/battery`:
//!   thin calls into services/ports, audit entry on success only
//! - gallery ordering/truncation (`gallery_entries`) and tile
//!   source precedence cache -> mbtiles -> fetch (`tile_data`)
//!   are policy too; they stay here only as named adapter
//!   configuration, with the precedence rule documented/tested
//!   as such (see integration stub in crates/phonekit/tests/).
//!
//! Also fix while here: the single 8 KiB `read` truncates request
//! bodies larger than the buffer (settings/checkin posts). Read
//! until end-of-headers + Content-Length, with a hard cap.
//!
//! Wiring target: `serve(status_source, config_store, services...)`
//! constructed in the composition root, instead of the handler
//! reaching for `home()`/`read_config()`/filesystem directly.
