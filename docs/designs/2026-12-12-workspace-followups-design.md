# Design: Workspace Follow-ups

Issues: #15 (edition 2024 + Cargo.lock), #16 (cargo-deny/insta CI jobs). Milestone: "Workspace follow-ups".

## Context Map

### Files to Modify

| File                       | Purpose            | Changes Needed                                                         |
| -------------------------- | ------------------ | ---------------------------------------------------------------------- |
| `Cargo.toml` (root)        | workspace manifest | `edition = "2024"` in `[workspace.package]` (single inheritance point) |
| `Cargo.lock`               | lockfile           | Regenerated for workspace layout, committed                            |
| `deny.toml`                | new                | License/advisory policy (below)                                        |
| `.github/workflows/ci.yml` | CI                 | `deny` job; `insta` job only under the adoption gate below             |
| `crates/*/Cargo.toml`      | member manifests   | No edits — all inherit `edition.workspace = true` already              |

### Dependencies (may need updates)

| File                                                | Relationship                                                                                                                          |
| --------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------- |
| `crates/phonekit-mac/src/main.rs` `gates()`         | runs `cargo fmt/clippy/test` locally — inherits edition automatically; unchanged                                                      |
| Termux deployment (README quickstart, mac `deploy`) | phone builds with Termux `rust` package — **edition 2024 needs rustc ≥ 1.85**; verify deployed Termux rust version before bump (Risk) |

### Test Coverage

| Test                                                       | Covers                                                                |
| ---------------------------------------------------------- | --------------------------------------------------------------------- |
| CI `fmt`/`clippy`/`test` jobs (landed on workspace branch) | Gate for the bump: must be green on 2021 first (issue #15 acceptance) |
| `phonekit-mac check`                                       | Same gates locally incl. mac crate under 2024                         |

Known 2024-sensitive constructs searched in tree today: none — no `gen` identifiers, no `set_var`/`remove_var`, no `unsafe`, no `extern` blocks, no `dyn` keyword-pattern changes in scope. (Re-grep at implementation time; the design records the search, not a guarantee.)

### Reference Patterns

| File                                     | Pattern                                                                         |
| ---------------------------------------- | ------------------------------------------------------------------------------- |
| root `Cargo.toml` `[workspace.package]`  | Single inheritance point — intended by the workspace layout                     |
| `.github/workflows/ci.yml` existing jobs | Job shape (`dtolnay/rust-toolchain`, `Swatinem/rust-cache`) copied for new jobs |

### Risk

- [ ] Breaks builds on rustc < 1.85 — Termux on the Galaxy S25 is the binding constraint (verify before bump; if Termux rust lags, defer #15 and record the version floor in README)
- [ ] `deny.toml` allow-list too narrow → CI red on transitive licences: mitigated by generating the list from `cargo deny list` output at implementation and allowing only permissive families below
- [ ] No production behaviour change in either item

## Goal

Bring the migrated workspace to current toolchain editions and dependency-policy hygiene without touching application code.

## Approved Approach

Edition bump as a single inheritance-point change gated on green 2021 CI and a verified Termux rustc ≥ 1.85; cargo-deny adopted immediately with a permissive-only policy; insta adopted only when a real snapshot test exists to guard (no speculative job).

## Crate Ownership

- **Owner crate**: workspace root (virtual manifest) — no member crate owns this work
- **Affected crates**: all four members inherit the edition; none edits its own manifest

## Public API

No Rust API changes. The complete surface of this design is manifest + CI configuration:

### Manifests (final shapes)

```toml
# Cargo.toml [workspace.package] — the only edition change
edition = "2024"
```

```toml
# deny.toml (new, repo root)
[advisories]
version = 2

[licenses]
default = "deny"
allow = [
    "MIT",
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "Zlib",
    "Unicode-3.0",
]
confidence-threshold = 0.8

[bans]
multiple-versions = "warn"
```

License-family rationale: every current direct dependency (`serde`, `serde_json`, `toml`, `pulldown-cmark`, `kamadak-exif`, `blake3`, `sha2`, `rusqlite`+bundled SQLite, `qrcode`, `image`) is MIT/Apache/BSD-family permissive; transitive deps (e.g. `image` codec crates, `hashbrown`) stay inside the families above. `Unicode-3.0` covers `unicode-ident`-lineage crates now shipping under Unicode-3.0 instead of MIT/Apache. Anything outside → explicit exception entry in `deny.toml` with a comment naming the crate and why, never a blanket allow. `fuzz/` is workspace-excluded and out of deny scope (nightly-only, `libfuzzer-sys`).

```yaml
# .github/workflows/ci.yml — new job, mirrors existing job shape
deny:
  runs-on: ubuntu-latest
  steps:
    - uses: actions/checkout@v4
    - uses: EmbarkStudios/cargo-deny-action@v2
      with:
        command: check advisories licenses bans
```

### Insta adoption gate (final rule, not a placeholder)

An `insta` CI job is added **iff** a PR adds the first insta snapshot test (candidate: `render_status_html`/`render_status_json` snapshots when the render module splits out, milestone 1 issue #1). The job then runs the normal test command with `INSTA_UPDATE=no` so unreviewed `.snap.new` files fail CI. Until that PR exists, no insta job and no `insta` dev-dependency — per joe-conventions, insta is a >60% adoption default _in repos already using it_; this repo does not, and the conventions table gates it on existing use. If the render-split PR proposes snapshots, this design amends by adding the dev-dependency + job in that same PR.

### Cargo.lock procedure (final)

1. On the bump branch: `cargo update --workspace` (rewrites lock only; no compile)
2. Commit `Cargo.lock` with the edition bump in the same PR
3. CI thereafter builds with `--locked` (add `--locked` to clippy/test invocations in the same change)

## Data Flow

1. Developer bumps `edition` in root manifest → all members inherit → CI fmt/clippy/nextest (2024) + Termux deploy build verify the phone toolchain clears 1.85.
2. `cargo update --workspace` → `Cargo.lock` committed → CI `--locked` builds pin the graph.
3. Every push/PR → cargo-deny job checks advisories/licenses/bans against `deny.toml`; new dependency PRs must clear the policy or add a documented exception.

## Hexagonal Boundaries

None — no ports, adapters, or production code. (Listed explicitly so the absence is a decision, not an omission.)

## Out of Scope

- Production or test-code changes (milestones 1–2 designs own those)
- MSRV declaration beyond the 2024 floor (no `rust-version` field added; Termux rust tracks latest)
- Publishing changes: crates are already publishable-shaped (path deps carry `version=`); no `cargo publish` automation in this design
- `cargo-audit` (<30% adoption minority; cargo-deny advisories cover the need)

## Alternatives Considered (rejected)

- **Per-crate edition bumps** — rejected: workspace inheritance exists precisely to avoid drift; one line changes all four crates.
- **Bump edition before the workspace split** — rejected: was sequencing, now moot (split landed first); would have mixed semantics risk into a pure move.
- **Deny-default-allow with a blocklist** — rejected: permissive allow-list is the workspace-owner norm (cargo-deny in 60% of sampled CIs) and fails closed on new mystery licences.
- **Add insta job + dev-dependency speculatively now** — rejected: no snapshot tests exist; a job guarding nothing is cargo cult. The adoption gate above is the trigger, recorded here so it isn't re-litigated.
- **`cargo-audit` instead of deny advisories** — rejected: 21% adoption minority vs deny's 60%; one tool instead of two.

## Risk

- [ ] Breaking API changes: **no** (edition bump can surface compile errors, not API breaks; any 2024-forced code edit is mechanical and called out in the PR)
- [ ] New external dependency: **no production dependency.** CI-only: `cargo-deny-action` (pinned major v2). Dev-dependency `insta` only under the adoption gate
- [ ] Feature flag required: **no**
- [ ] Toolchain floor: rustc ≥ 1.85 everywhere — GitHub runners (latest stable, fine) and **Termux on the S25 (verify `rustc --version` on device before merging #15; if < 1.85, defer and document the floor)**
