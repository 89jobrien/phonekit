//! Config persistence adapter: ~/.phonekit.toml (canonical) with
//! legacy ~/.phonekit.conf key=value fallback.
//!
//! TODO(solid/config-store): extract `read_config`/`write_config`
//! and the TOML (de)serialisation structs from lib.rs into an
//! adapter implementing the domain `ConfigStore` port
//! (phonekit-domain ports stub), constructed with explicit paths:
//! `FileConfigStore::new(toml_path, legacy_path)`.
//!
//! Requirements when implemented:
//! - TOML parse failure is an error the caller can see (today:
//!   silent fallback makes a broken config file invisible).
//! - write is atomic-ish: write temp file + rename, matching the
//!   tile-cache pattern already used in lib.rs (`tile_data`).
//! - Round-trip property: parse(write(cfg)) == cfg for all fields
//!   incl. geofence table and tile_fetch_enabled=false (property
//!   test TODO lives in phonekit-domain tests/property.rs).
//! - One construction-time read; callers hold the loaded config
//!   instead of re-reading disk per use (see DI TODO in lib.rs).
