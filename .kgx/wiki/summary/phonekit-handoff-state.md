# Phonekit Handoff State

Project state file `.ctx/HANDOFF.phonekit.phonekit.yaml`: a list of open items (priority, status, title, description, files) plus a session log for [[phonekit]]. Maintained via the handoff skill, not written to the repo root.

## Items

- generalize-mac-tunnel-default (P1): remove the hardcoded phone IP fallback in the phonekit-mac tunnel.
- termux-boot-persistence (P1): Termux:Boot so services return after reboot (app now installed on the phone).
- execute-hexagonal-plan (P1): the [[Hexagonal Completion Design]] plan t1-t10.
- workspace-branch-ci-green (P1): first green CI on the workspace branch, then a PR.
- approve-testing-workspace-designs (P2): testing and workspace-followups designs awaiting approval and planning.
- pmtiles-vector-map (P2): stretch vector map with vendored MapLibre.
- termux-api-bind-fix (P2): matched-source Termux reinstall to unlock Termux:API (signature mismatch).
- roadmap-13-15 (P2): clipboard sync-back, page auto-refresh/favicon, Mac desktop alerts.

## Sessions

1. Built phonekit + phonekit-mac end-to-end and published to GitHub/crates.io (phonekit 0.1.1, phonekit-mac 0.1.0).
2. Migrated to the 4-crate workspace, ran SOLID/testing audits, filed 16 issues under 3 milestones, wrote 3 design docs, ingested the hexagonal plan.
3. Built the whole-home phone dotfiles bootstrap (design -> plan -> t1-t12), seeded the private repo from the live phone, and verified `phonekit-mac provision` end-to-end (`doctor`: phone dotfiles in sync).
