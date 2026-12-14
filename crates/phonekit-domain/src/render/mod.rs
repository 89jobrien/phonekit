//! Presentation rendering — extracted here from lib.rs during the
//! module split. Rendering is presentation, not domain: these
//! functions are pure and well tested today, so the move is
//! behaviour-neutral, but status/gallery/settings/map HTML, JSON
//! rendering and HTTP form parsing each change for different
//! reasons than the business rules behind them.
//!
//! TODO(solid/render): move out of lib.rs, function groups:
//! - status page: render_status_html, render_status_text,
//!   render_status_json, render_battery_json, format_uptime,
//!   format_age, render_battery_sparkline
//! - gallery/map: render_gallery_html, render_map_html,
//!   render_interactive_map_html (+ MAP_PAGE_TEMPLATE),
//!   map_tile, valid_tile
//! - settings: render_settings_html, parse_form, url_decode
//!   (form decoding is HTTP-shaped input handling; keep parse_state
//!   of PhonekitConfig itself in config, per the module-split TODO
//!   in lib.rs)
//! - check-ins/notes: render_checkin_md, checkin_filename,
//!   md_notes, escape_html, escape_json (shared escaping helpers
//!   stay with whichever group owns them — do not duplicate)
//!
//! Note for testing: rendered output is exactly what snapshot tests
//! are for. When the move happens, consider insta snapshots for
//! render_status_html/json (see tests/property.rs TODOs in this
//! crate; insta is a >60%-adoption convention in this workspace
//! owner's repos but is NOT currently wired in this repo's CI —
//! add only together with the ci.yml nextest/insta jobs).
