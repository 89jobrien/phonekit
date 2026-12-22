# phonekit

Termux phone toolkit: tailnet status page, photo watcher, location and
gallery server for Android. This crate is the **composition root** —
the binary that wires the domain (`phonekit-domain`) to the adapters
(`phonekit-infra`) and dispatches CLI subcommands. It contains no
business rules of its own; use-case logic lives in domain services.

Part of the phonekit workspace; see the repo root README for features,
configuration, and quickstart.

## Usage

```sh
phonekit serve          # status page HTTP server (tailnet bind)
phonekit watch          # DCIM photo watcher + hourly battery/netinfo logs
phonekit up             # wake-lock + runsvdir + sv up watch/serve + healthz check
phonekit bootstrap [--dry-run] [--from DIR]   # converge dotfiles snapshot (packages, files, secrets, repos, services)
phonekit dotfiles <status|export> [--from DIR] [--json]  # drift report / capture live state
phonekit battery        # current battery line
phonekit location       # latest GPS fix as JSON
phonekit gps-poll [network|gps|passive]  # one Termux:API fix into the outbox
phonekit dedupe [--quarantine]
phonekit rename-photos [--apply]
phonekit index-photos
phonekit status         # plain-text status report
phonekit clip <get|set text>
phonekit qr <text>
phonekit storage-report
phonekit netinfo
phonekit bwtest
phonekit gitbackup
phonekit logship
phonekit clean
```

Runs under termux-services (`runsv`) as `phonekit-watch` /
`phonekit-serve` on the phone; the macOS companion crate
(`phonekit-mac`) operates it (deploy, provision, tunnel, doctor, smoke
checks).

## Design & tests

- Designs: `docs/designs/2026-12-12-hexagonal-completion-design.md`,
  `docs/designs/2026-12-16-phone-dotfiles-design.md`
- Binary-level tests: `tests/integration_serve.rs` (serve wiring with a
  temp HOME and ephemeral port), `tests/route_policy.rs` (default-deny
  posture: POST-only hooks, 404 for unrouted/traversal paths, settings
  round-trip), and `tests/regression.rs` (permanent fixed-bug suite)
