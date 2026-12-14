# phonekit-mac

macOS companion for [phonekit](https://github.com/89jobrien/phonekit): the
operator CLI for the phone-side daemon.

Workspace member alongside `phonekit`, `phonekit-domain`, and
`phonekit-infra`; it has no dependency on the phone crates (operator
tooling only, talks to the phone over SSH/HTTP).

Subcommands: `doctor` (layered health checks), `tunnel` (self-healing SSH
forward supervisor), `pregen` (thumbnail cache generation from the Syncthing
DCIM mirror), `deploy` (rsync + rebuild + restart on the phone), `smoke`
(live page checks), `check` (workspace fmt/test/clippy gates), `status`
(pretty-print the phone status JSON), `swiftbar` (renders the SwiftBar menu).

See the repo root README for configuration (`~/.swiftbar/phonekit.conf`:
`map_provider`, `phone_ip`, `phone_port`) and the SSH alias `phone`
expected in `~/.tailscale/config/ssh-phone-config`.
