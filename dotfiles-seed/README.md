# phone-dotfiles

Private dotfiles for the Termux phone (Galaxy S25): whole-home snapshot,
package list, repo clones, and age-encrypted secrets, restored by
`phonekit bootstrap` on the phone or `phonekit-mac provision` from the Mac.

## Phase 0 — manual (Android-level, cannot be automated from Termux)

Do these once on a fresh phone before provisioning:

1. Install the matched F-Droid set: Termux, Termux:API, Termux:Boot
   (signatures must match; the Play-store Termux:API stub does not work).
2. Sign in to Tailscale (Android app).
3. In Termux: `pkg install openssh`, paste the Mac SSH public key into
   `~/.ssh/authorized_keys`, start sshd (`sv-enable sshd` or run `sshd`).
   Both `authorized_keys` and `~/.phonekit.toml` are operator-owned: they are
   captured by `phonekit dotfiles export`, never seeded as placeholders
   (applying a placeholder over a live file locks you out).
4. Pair Syncthing-android folders (DCIM, notes, gps-logger) and configure
   OwnTracks (endpoint: Mac ingest, port 8401) and GPS Logger export.
5. Set battery usage to **Unrestricted** for Termux, Tailscale, and
   Syncthing so Samsung does not freeze them.

## Restore flows

Mac-driven (primary):

```sh
phonekit-mac provision --dry-run   # preview the plan
phonekit-mac provision             # cross-compile, push dotfiles + secrets, bootstrap, verify
phonekit-mac doctor                # ALL UP incl. phone dotfiles check
```

On-phone fallback (Mac unreachable): get this repo plus a `phonekit-bin`
artefact onto the phone (provision drops one; it is gitignored, never
committed), then `sh bootstrap.sh`. On-phone `cargo build` is broken
(Termux rustc 1.100.1) — the binary is always cross-compiled on the Mac.

## Capture flow

```sh
phonekit dotfiles export   # snapshot $HOME, refresh packages.txt + paths.toml + secrets.age
phonekit dotfiles status   # drift report (add --json for phonekit-mac doctor)
```

Export prints review lines (`NEW <path> (<size> bytes)` / `GONE <path>`)
for anything newly captured or lost since the last snapshot — review
them before committing. Denied paths (`manifest.toml` `deny`) are never
snapshotted: caches, `target/`, rust registry, logs, and the location
DB (the Mac holds the canonical copy). `.cargo/credentials.toml` and
SSH keys travel only inside `secrets.age`.

## Secrets escrow

`secrets.age` is dual-recipient age ciphertext (phone pubkey + Mac
escrow pubkey in `pubkeys/`). The Mac escrow private key lives at
`~/.config/phonekit/age.key` (0600) — generate with
`age-keygen -o ~/.config/phonekit/age.key`, commit only the `.pub`,
and back the private key up in 1Password. `provision` decrypts on the
Mac and pushes key material over SSH; the staging dir is shredded.

## Rust

Toolchain reinstalls from `packages.txt` (Termux `rust` package);
`.cargo/config.toml` restores from the snapshot and
`.cargo/credentials.toml` from `secrets.age`. Registry cache
re-downloads on first build. Phonekit itself is cross-compiled on the
Mac (`provision` does this), not built on the phone.
