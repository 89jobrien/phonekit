# secrets.age

Dual-recipient age ciphertext in [[89jobrien/phone-dotfiles]]: encrypted to the phone age pubkey and the Mac [[age escrow key]], carrying the phone SSH client key, the phone age key, Termux sshd host keys, and .cargo/credentials.toml.

Private keys never enter the plaintext snapshot: .ssh/phonekit-age.key and .ssh/id_ed25519 are denylisted at export.
