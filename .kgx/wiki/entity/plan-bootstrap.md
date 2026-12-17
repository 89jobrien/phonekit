# plan_bootstrap

Pure domain function (`phonekit_domain::services::dotfiles::plan_bootstrap(state: &BootstrapState) -> Vec<BootstrapStep>`) that decides the ordered convergence steps: packages, storage link, file copies, secrets restore, repo clones (after secrets so SSH auth works), down-file removal, bring-up, checklist.

Mirrors the bringup::plan_up precedent: planning is pure over an observed snapshot; the [[Dotfiles]] adapter executes.
