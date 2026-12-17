# provision

`phonekit-mac provision [--dry-run]`: the Mac-driven restore path. Cross-compiles phonekit with the [[android ndk]], rsyncs the dotfiles checkout and the binary, decrypts [[secrets.age]] with the [[age escrow key]], pushes key material over SSH (staging dir shredded), ensures the phone pubkey in the Mac authorized_keys, runs the remote bootstrap.sh and `phonekit bootstrap`, then doctor.

Bug fixed live 2026-12-16: skip absent secrets staging dirs; tolerate a missing phone client key.
