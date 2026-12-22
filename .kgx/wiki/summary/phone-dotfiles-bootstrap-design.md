# Phone Dotfiles Bootstrap Design

Whole-home restore design approved 2026-12-16 (`docs/designs/2026-12-16-phone-dotfiles-design.md`, superseding the earlier phonekit-stack-only revision): a fresh or wiped Termux is restored to the user's whole home directory plus the full phonekit stack, driven from the Mac, with only Android-app installs left manual.

## Decisions

- Source of truth: private repo [[89jobrien/phone-dotfiles]] (real values + ciphertext).
- Secrets: dual-recipient [[secrets.age]] (phone pubkey + Mac [[age escrow key]]), never plaintext in git or the snapshot.
- Scope: whole home directory, including Rust state (toolchain reinstalls; `.cargo/config.toml` snapshot; `.cargo/credentials.toml` in secrets; registry cache re-downloads).
- Driver: both, Mac primary (`[[provision]]`), on-phone `bootstrap.sh` fallback.
- Capture: snapshot-all with a [[review gate]] over newly seen paths.
- Repos: restored by cloning from a remotes list, after secrets so SSH auth works.

## Architecture

Three actors: the private repo (manifest.toml denylist/repos/checklist, generated [[PathsManifest]], packages.txt, snapshot tree, secrets, pubkeys), the phone (`phonekit bootstrap`, `phonekit dotfiles status|export`), and the Mac companion (`phonekit-mac provision`).

Data flows:

1. Converge: manifest + paths + probes -> observe -> [[plan_bootstrap]] -> executor (`pkg install`, storage link, atomic copies with `.dotfiles-bak`, age restore, `git clone`, down-file removal, `phonekit up`).
2. Capture: walk $HOME minus denylist -> snapshot + regenerated paths + packages -> review-gate lines vs previous manifest -> human commit.
3. Provision: Mac cross-compiles phonekit ([[android-ndk]] linker), rsyncs checkout + binary, decrypts secrets, pushes key material over SSH, shreds staging, remote bootstrap, `doctor` verification.

## Boundaries and risk

No new port trait: the planner is pure over an observed snapshot value (the `bringup::plan_up` precedent); the `Dotfiles` adapter owns every effect; `provision` is a driving adapter. Apply is convergent-only (never deletes), all entry points support `--dry-run`, and additive-only API changes. The `age` Termux package was unverified at design time (later confirmed available).

Implementation: [[Phone Home Restore Implementation Plan]].
