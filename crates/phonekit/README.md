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

## How it runs on the phone

- `phonekit-watch` and `phonekit-serve` are runit units under
  `$PREFIX/var/service`, supervised by termux-services (`runsvdir`).
- Termux:Boot runs `~/.termux/boot/phonekit.sh` (wake-lock + detached
  runsvdir) so the stack returns after a reboot.
- Samsung can freeze the Termux uid in the background; `phonekit up`
  revives wake-lock, supervision, units, and verifies `/healthz` in one
  step.
- `phonekit serve` binds `serve_addr` from `~/.phonekit.toml` (the tailnet
  IP) and logs to `$HOME/phonekit-*.log` when spawned detached.
- `bootstrap`/`dotfiles` converge or capture the phone against the private
  dotfiles repo (see `dotfiles-seed/README.md`).

The macOS companion (`phonekit-mac`) operates the phone remotely: deploy,
provision, tunnel, doctor, smoke.
