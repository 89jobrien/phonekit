# Hexagonal Completion Design

Design (`docs/designs/2026-12-12-hexagonal-completion-design.md`, issues #1-#7) to finish the hexagonal split of the phonekit workspace: domain services own every business rule, five new ports cover the previously concrete infra seams, and adapters/mains only translate and wire.

## Decisions

- Extract services-and-ports-with-consumers: services first where rules are stranded (`main.rs`, `handle_stream`), each port landing with the service that consumes it; module splits are behaviour-neutral and ride along.
- Owner crate [[phonekit-domain]] (services and ports are domain concepts; zero external dependencies preserved); affected: [[phonekit-infra]], phonekit. phonekit-mac unaffected.
- Ports land only with a consumer: no speculative trait-per-function.

## API surface

Ports in `phonekit_domain::ports`: BatteryProbe, PhotoSync, ConfigStore, DirectoryScanner, ExifExtractor, LocationHistory, StatusSource. Contracts: scanner never panics; `LocationHistory::append` only for non-duplicates (the service decides); `ConfigStore::load` error means "file exists but unparsable", never conflated with missing.

Services in `phonekit_domain::services`: `dedupe_quarantine_candidates`, `plan_renames`, `apply_settings_form`, `assemble_status` ([[StatusSnapshot]] -> StatusReport), `battery_poll`, `format_index_entries`, and [[OwnTracksIngest]] over LocationHistory.

Adapters: [[FileConfigStore]], [[RsyncPhotoSync]] (unit struct becomes fielded), FilesystemScanner, KamadakExifExtractor, FileLocationHistory, TermuxStatusSource, [[HttpServer]] (driving adapter with Content-Length request reads).

## Rejected alternatives

Ports for everything up front; generic `HttpServer<C, H, S, B>` (generic explosion); extracting the whole watch loop into the domain (driver mechanics); AlertSink/AuditLog ports (YAGNI); flat `<name>.rs` files (directory `mod.rs` is the owner convention); breaking RsyncPhotoSync with no wrapper.

## Risk

One breaking change (`RsyncPhotoSync` literal construction, in-repo call sites only), no new dependencies, no persisted-format or CLI-output changes.
