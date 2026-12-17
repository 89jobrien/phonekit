# Phone Dotfiles Bootstrap Design

Whole-home restore design approved 2026-12-16: a private repo (89jobrien/phone-dotfiles) holds a snapshot of $HOME plus a generated paths manifest and age-encrypted secrets. The phone converges per file; the Mac drives provisioning.

Key ideas: [[snapshot-and-converge]], [[review gate]] on capture, [[secrets.age]] dual-recipient to the phone and the [[age escrow key]] on the Mac, repo clones after secrets restore, selective Rust restore.

Supersedes the earlier phonekit-stack-only revision. Implementation: [[Phone Home Restore Implementation Plan]].
