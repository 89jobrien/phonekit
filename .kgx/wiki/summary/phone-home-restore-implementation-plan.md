# Phone Home Restore Implementation Plan

Task plan `.ctx/godmode/plans/2026-12-16-phone-home-restore.md` executing the [[Phone Dotfiles Bootstrap Design]]. Ingested as `2026-12-16-phone-home-restore-t1..t12` in the local godmode graph.

## Tasks

1. Domain planner: [[FileState]], [[FileEntry]], [[RepoSpec]], [[BootstrapState]], [[BootstrapStep]], [[plan_bootstrap]], `format_bootstrap_step`, `summarize_drift`, `review_gate_lines`.
2. Infra manifest/paths/observe: `Manifest` (deny, repos, checklist, secrets), [[PathsManifest]], [[PathRecord]], `Dotfiles::observe`, denylist matching, atomic `copy_file`.
3. Infra apply executor: packages, storage, copies, clone, down files, bring-up, and age secrets restore.
4. Infra export, status JSON, and the CLI wrapper functions.
5. Phone CLI dispatch: `phonekit bootstrap [--dry-run] [--from DIR]`, `phonekit dotfiles <status|export>` plus binary-spawn tests.
6. Dotfiles seed: manifest, packages, [[PathsManifest]] hashes, service units, boot script, `bootstrap.sh`, README.
7. Mac helpers: ssh helpers, NDK clang discovery, provision plan rendering, authorized_keys upsert, stage shredding.
8. Mac `provision` command and the doctor dotfiles-drift check.
9. Docs.
10. Operator: private repo, escrow key, NDK + rust target, age on both sides.
11. Operator: first whole-home export, review gate, commit the private repo.
12. Operator: provision dry-run, real run, doctor/smoke verification, idempotence.

## Constraints

Verification venue is CI only (local cargo is barred in this environment): `taskit check fmt` locally, commit on `develop`, push, watch `gh run` before the next task. `**Run**` annotations carry the local gate only; no `--auto-done`.

## Status

t1-t9 code tasks complete with CI green; t10-t12 operator tasks executed live on 2026-12-16 - the private repo was seeded from the phone, and `phonekit-mac provision` was verified with `doctor` reporting phone dotfiles in sync.
