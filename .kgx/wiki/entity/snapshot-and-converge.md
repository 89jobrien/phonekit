# snapshot-and-converge

Apply architecture chosen for the phone dotfiles: the private repo stores a snapshot tree plus a generated manifest (mode, sha256, size per path); the phone copies files into place atomically (never symlinks) and reports drift instead of deleting.

Chosen over a symlink farm (atomic-rename writers would silently detach symlinks) and a Mac-generated tarball (weak on-phone fallback). See [[Phone Dotfiles Bootstrap Design]].
