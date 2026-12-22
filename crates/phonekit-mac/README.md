# phonekit-mac

macOS companion for [phonekit](https://github.com/89jobrien/phonekit): the
operator CLI for the phone-side daemon.

Workspace member alongside `phonekit`, `phonekit-domain`, and
`phonekit-infra`; it shares the domain parsers and the SQLite location
store with the phone crates, and reaches the phone over the tailnet
(direct HTTP first, SSH tunnel as backup).

Subcommands: `doctor` (layered health checks, incl. phone dotfiles drift),
`tunnel` (self-healing SSH forward supervisor, used only while direct
tailnet access is down), `pregen` (thumbnail cache generation from the
Syncthing DCIM mirror), `deploy` (one-liner install: Mac cross-compile,
stop units, push, `phonekit up`), `provision` (fresh-phone restore:
cross-compile, push dotfiles checkout + binary, decrypt and push secrets
from the Mac escrow key, remote bootstrap, doctor verify; `--dry-run`
prints the plan), `smoke` (live page checks), `check` (workspace
fmt/test/clippy gates), `status` (pretty-print the phone status JSON),
`swiftbar` (renders the SwiftBar menu), `locate` (one-shot Mac location
into the store), `ingest` (Tier-2 receiver +
mirror server: OwnTracks posts, phone outbox `/events`, mirror `/` +
`/location` pages and phone-page parity routes (`/map`, `/gallery`,
`/settings`, `/notes`, `/hook/*`) backed by the Syncthing photo/notes
mirrors, on 127.0.0.1:8401).

See the repo root README for configuration (`~/.swiftbar/phonekit.conf`:
`map_provider`, `phone_ip`, `phone_port`) and the SSH alias `phone`
expected in `~/.tailscale/config/ssh-phone-config`.
