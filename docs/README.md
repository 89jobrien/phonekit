# docs

Documentation for the phonekit workspace.

| Path               | Contents                                                                                                                                                       |
| ------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ARCHITECTURE.md`  | How the workspace fits together: crate ownership, runtime topology, data flows, storage layout, key decisions, failure modes.                                  |
| `API-REFERENCE.md` | Every public declaration of `phonekit-domain` and `phonekit-infra` with signatures and purposes.                                                               |
| `public-api/`      | `cargo public-api --simplified` baselines (`phonekit-domain.txt`, `phonekit-infra.txt`) generated with the pinned nightly; the CI `api` job fails on any diff. |
| `designs/`         | Dated design records, one per feature: hexagonal completion, testing dimensions, workspace follow-ups, phone dotfiles bootstrap.                               |

Crate-level docs live next to the code (`crates/*/README.md`); the root
`README.md` covers features, configuration, and quickstart, and `AGENTS.md`
captures environment quirks for agents working in this repo.
