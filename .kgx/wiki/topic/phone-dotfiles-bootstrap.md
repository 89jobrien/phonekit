# phone dotfiles bootstrap

Synthesis: the 2026-12-16 phone config system. Capture: export walks $HOME minus a denylist, writes [[PathsManifest]], packages.txt, and re-encrypts [[secrets.age]]; new and gone paths go through a [[review gate]] before commit to [[89jobrien/phone-dotfiles]].

Restore: [[provision]] from the Mac (or bootstrap.sh on-phone fallback) installs packages, restores secrets, clones repos, converges files, and runs phonekit up; doctor verifies including a dotfiles drift check. Design: [[Phone Dotfiles Bootstrap Design]]; execution: [[Phone Home Restore Implementation Plan]].

## See also

Core: [[phonekit]] - [[phonekit-mac]] - [[termux]] - [[android-ndk]] - [[age escrow key]]

Architecture: [[snapshot-and-converge]] - [[dotfiles]] - [[plan_bootstrap]] - [[BootstrapState]] - [[BootstrapStep]]

Types: [[PathsManifest]] - [[PathRecord]] - [[ExportReport]]

Hexagonal: [[phonekit-domain]] - [[phonekit-infra]] - [[FileConfigStore]] - [[RsyncPhotoSync]] - [[OwnTracksIngest]] - [[HttpServer]] - [[StatusSnapshot]]
