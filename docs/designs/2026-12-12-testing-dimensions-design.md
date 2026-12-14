# Design: Testing Dimensions

Issues: #8 (property), #9 (fuzz CI), #10 (model-check), #11 (conformance), #12 (integration), #13 (unit restructure), #14 (regression). Milestone: "Testing: seven dimensions". Depends on: workspace split (landed as stubs on `feat/rust-workspace`) and, for #11, the constructor-injection issue #6.

## Context Map

### Files to Modify

| File                                                       | Purpose                 | Changes Needed                                                                                      |
| ---------------------------------------------------------- | ----------------------- | --------------------------------------------------------------------------------------------------- |
| `crates/phonekit-domain/Cargo.toml`                        | manifest                | `[dev-dependencies]`: `proptest`, `kani` (see API)                                                  |
| `crates/phonekit-domain/tests/property.rs`                 | 8 ignored placeholders  | Real proptest suites + strategies                                                                   |
| `crates/phonekit-domain/src/kani_proofs.rs`                | cfg(kani) stub          | Two proof harnesses                                                                                 |
| `crates/phonekit-domain/src/lib.rs`                        | `parse_uptime_output`   | Saturating day multiplication if proptest/fuzz finds overflow (production change, regression-first) |
| `crates/phonekit-infra/tests/conformance_battery_probe.rs` | Fake suite exists       | Live `TermuxBatteryProbe` test stays `#[ignore]`d, gains run instructions                           |
| `crates/phonekit-infra/tests/conformance_photo_sync.rs`    | Fake suite exists       | Live test un-ignored in CI via fake `rsync` on PATH (after #6)                                      |
| `crates/phonekit/tests/integration_serve.rs`               | 2 ignored placeholders  | Binary-spawn harness + 4 cases                                                                      |
| `crates/phonekit/tests/common/mod.rs`                      | new                     | `TestServer` spawn harness shared by integration/regression                                         |
| `crates/phonekit/tests/regression.rs`                      | placeholder             | First real cases (8 KiB truncation lives with #7 fix)                                               |
| `crates/phonekit/Cargo.toml`                               | manifest                | `[dev-dependencies]`: `tempfile`                                                                    |
| `fuzz/Cargo.toml`, `fuzz/fuzz_targets/*.rs`                | 4 targets exist         | CI wiring only; corpus grows                                                                        |
| `.github/workflows/ci.yml`                                 | fmt/clippy/nextest jobs | Nightly fuzz job; Kani job only if #10 proceeds                                                     |

### Dependencies (may need updates)

| File                                                 | Relationship                                                                           |
| ---------------------------------------------------- | -------------------------------------------------------------------------------------- |
| `crates/phonekit-domain/src/kani_proofs.rs`          | `#[cfg(kani)] mod` declared in lib.rs — unchanged                                      |
| `crates/phonekit-infra/src/http/mod.rs` (post-#3/#7) | integration tests exercise it black-box; body-read fix is precondition for >8 KiB case |
| `crates/phonekit-mac/src/main.rs` `gates()`          | runs `cargo test --workspace` — new tests run under `phonekit-mac check` automatically |

### Test Coverage (today, per dimension)

| Dimension   | Status                                                                        |
| ----------- | ----------------------------------------------------------------------------- |
| Unit        | 28 tests (25 domain inline, 1 infra inline, 2 mac); bundled/naming debt = #13 |
| Property    | 0 (8 ignored placeholders)                                                    |
| Fuzz        | targets + seeds exist, never run                                              |
| Model Check | 0 (2 harnesses stubbed)                                                       |
| Conformance | fakes only; real impls untested                                               |
| Integration | manual `phonekit-mac smoke` only                                              |
| Regression  | no labeled cases; 4 regression-shaped inline tests                            |

### Reference Patterns

| File                                    | Pattern to Follow                                                  |
| --------------------------------------- | ------------------------------------------------------------------ |
| domain tests `FakeProbe`/`FakeSync`     | hand-rolled doubles; conformance suites already mirror this        |
| `fuzz/fuzz_targets/fuzz_gpx_parse.rs`   | `fuzz_target!` asserting light invariants beyond crash-freedom     |
| `mac/src/main.rs` `sha256_known_vector` | known-answer test style retained for mac crate (out of scope here) |

### Risk

- [ ] New dev-dependencies (`proptest`, `tempfile`, `kani`) — test-only, no production closure change
- [ ] CI time: fuzz budget capped 30 s/target; proptest default case counts only
- [ ] `parse_uptime_output` fix (#8/#9/#10 converge on it) is the only production-code change this design can trigger — regression-first per #14

## Goal

Close the six missing testing dimensions (property, fuzz, model-check, conformance, integration, regression) and clean up the unit dimension, without changing production behaviour beyond fixes the new tests uncover.

## Approved Approach

Dimension-by-dimension in lifecycle order (unit restructure first as the foundation, then property, then fuzz, conformance and integration at their seams, Kani only where cheaper than sampling, regression process seeded by the first found bugs) — per the testing-philosophy ladder.

## Crate Ownership

- **Owner crate**: split by crate under test — property/Kani in `phonekit-domain`, conformance in `phonekit-infra`, integration/regression in `phonekit` (binary), fuzz in the excluded `fuzz/` crate
- **Affected crates**: `.github/workflows/ci.yml` (fuzz job). Production crates change only if a new test exposes a bug (#14 rule)

## Public API

All signatures below are test-only or `#[cfg(kani)]`; none are production API.

### Traits

None new. Conformance suites reuse the existing ports (`phonekit_domain::BatteryProbe`, `::PhotoSync`).

### Types (test code only)

```rust
// crates/phonekit-infra/tests/conformance_battery_probe.rs (exists)
struct FakeProbe {
    readings: RefCell<Vec<Result<BatteryReading, String>>>,
}
fn assert_battery_probe_contract<P: BatteryProbe>(probe: &P);

// crates/phonekit-infra/tests/conformance_photo_sync.rs (exists)
struct FakeSync {
    calls: RefCell<Vec<(PathBuf, Vec<PathBuf>)>>,
}
fn assert_photo_sync_contract<S: PhotoSync>(sync: &S, root: &Path);

// crates/phonekit/tests/common/mod.rs (new)
pub struct TestServer {
    child: std::process::Child,
    pub base_url: String,
    pub home: PathBuf,
}
impl TestServer {
    pub fn spawn() -> Self; // temp HOME, ephemeral port, wait-for-/healthz (no sleeps)
    pub fn get(&self, path: &str) -> (u16, String);
    pub fn post(&self, path: &str, body: &str) -> (u16, String);
}
impl Drop for TestServer {
    fn drop(&mut self); // kill + reap child; tempdir cleans up HOME
}

// crates/phonekit-domain/tests/property.rs strategies (new, test-only)
fn arb_battery_reading() -> impl Strategy<Value = BatteryReading>;
fn arb_location_fix() -> impl Strategy<Value = LocationFix>;
fn arb_snapshot() -> impl Strategy<Value = Snapshot>;
```

### Functions

```rust
// property (phonekit-domain tests/property.rs) — one proptest! block per placeholder:
fn prop_uptime_never_panics(text: String) -> ();
fn prop_rename_target_collision_free(dt: String, ext: String, taken: Vec<String>) -> ();
fn prop_valid_tile_bounds(zoom: u32, x: u32, y: u32) -> ();
fn prop_map_tile_bounds(lat: f64, lon: f64, zoom: u32) -> ();
fn prop_url_decode_never_panics(text: String) -> ();
fn prop_trip_miles_invariants(fixes: Vec<LocationFix>, now_epoch: u64) -> ();
fn prop_parse_config_never_panics(text: String) -> ();
fn prop_parse_last_gpx_never_panics(text: String) -> ();
fn prop_watch_state_no_double_emission(attempts: Vec<(Snapshot, u64)>) -> (); // (snapshot, epoch_secs) attempts in order

// kani (phonekit-domain src/kani_proofs.rs, #[cfg(kani)])
#[kani::proof]
fn prove_valid_tile_never_panics();
#[kani::proof]
#[kani::unwind(2)]
fn prove_parse_uptime_no_overflow_huge_days();

// conformance live arms (phonekit-infra tests/)
fn termux_battery_probe_satisfies_contract_on_device(); // #[ignore], Termux only
fn rsync_photo_sync_satisfies_contract_against_fake_rsync(); // CI, fake rsync on PATH
```

Invariant details beyond the placeholders: `prop_valid_tile_bounds` assumes nothing about zoom (0..=u32::MAX via `any::<u32>()` strategy equivalent) and asserts no panic for all values — the guard ordering is the property; `prop_map_tile_bounds` strategies bound lat to -85..=85 and zoom to 0..=19 (real domain constraints, documented in the test). `prop_watch_state_no_double_emission` drives `WatchState::observe` with generated snapshot edits against a fake clock (`SystemTime` values from the strategy) and asserts an emitted set is never re-emitted unchanged.

### Dependencies (dev-only)

```toml
# crates/phonekit-domain/Cargo.toml [dev-dependencies]
proptest = "1"
kani = "0.38"        # version pinned at implementation; cfg(kani)-gated code only

# crates/phonekit/Cargo.toml [dev-dependencies]
tempfile = "3"
```

`libfuzzer-sys` stays only in the excluded `fuzz/` crate (already declared).

## Data Flow

1. **Property**: proptest strategies → domain pure functions → invariant assertions; counterexamples shrink into committed `proptest-regressions/*.txt` seeds.
2. **Fuzz**: arbitrary bytes → `fuzz_target!` parsers (GPX/config/form/uptime) → crash or invariant violation → minimised corpus entry (permanent) + regression test in the owning crate.
3. **Conformance**: contract fns → Fake (CI, today) and real adapters (Termux/`#[ignore]`; fake-rsync PATH shim in CI).
4. **Integration**: `TestServer::spawn` (temp HOME + `phonekit.toml` with ephemeral `serve_addr`) → HTTP cases 1–4 from issue #12 → assertions on responses and files under HOME.
5. **Regression**: production bug → minimal failing test in `crates/phonekit/tests/regression.rs` (or owning crate) → fix → green forever.

## Hexagonal Boundaries

- **Ports under test**: `BatteryProbe`, `PhotoSync` (existing, phonekit-domain::ports after milestone 1)
- **Adapters under test**: `TermuxBatteryProbe`, `RsyncPhotoSync` (phonekit-infra) — the only place live Termux/rsync behaviour is exercised
- **Fake adapter**: `rsync` shim script on PATH recording argv/stdin (test fixture in `crates/phonekit-infra/tests/fixtures/`, not a crate)

## Out of Scope

- Production refactors (milestone 1 design), except a regression-first fix when a new test exposes a bug
- Coverage tooling (`cargo-llvm-cov` etc.): <30% adoption convention, not demanded
- Android/Termux CI runners: live battery test stays manual/`#[ignore]`
- Snapshot testing (insta): gated on adoption decision in the workspace-followups design
- `phonekit-mac` beyond its existing 2 unit tests (ops companion; `doctor`/`smoke` are its manual tier)

## Alternatives Considered (rejected)

- **Fuzz-first for GPX instead of property** — rejected as the _first_ step: proptest `String` strategies already prove panic-freedom on the pure parser with zero nightly infrastructure; byte-level fuzz is reserved for the CI-nightly layer (#9) where it adds value on config/form bytes.
- **In-process integration tests** (call `HttpServer::serve` on a thread) — rejected: would skip the composition root (arg parsing, config-from-file, bind) which is exactly the wiring integration tests exist to cover; also forces `HttpServer` generic over fakes (see hexagonal design rejection).
- **Hand-rolled tempdir helper instead of `tempfile`** — rejected: unique-name + cleanup-on-drop + race safety is solved; a hand-rolled version is ~40 lines reimplementing it. Dev-dependency only, zero production closure impact.
- **Kani for `WatchState` reachability** — rejected: symbolic `SystemTime`/HashMap harness extraction costs more than the sampled sequence property; revisit only if a real invariant violation ships.
- **Mocking frameworks for fakes** — rejected per testing-philosophy rule (fakes over mocks; `FakeProbe`/`FakeSync` already hand-rolled).
- **`#[ignore]` everything live, including PhotoSync** — rejected: with constructor injection (#6) a fake-rsync conformance test runs in CI; only the Termux battery arm genuinely needs a device.

## Risk

- [ ] Breaking API changes: **no** (test-only signatures; the one possible production fix — saturating `parse_uptime_output` — is behaviour-preserving for all realistic inputs and five-digit day counts upward)
- [ ] New external dependency: **yes, dev-only** — `proptest` (property engine; the dimension requires it), `tempfile` (test HOME), `kani` (proof harness; behind `cfg(kani)`, inert in normal builds). None enter the production dependency graph (`cargo tree -e no-dev` unchanged)
- [ ] Feature flag required: **no**
- [ ] CI time/flake risk: fuzz capped at 30 s/target nightly-plus-push; integration tests use ephemeral ports and health-waiting, no sleeps
