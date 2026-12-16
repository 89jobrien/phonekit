#!/bin/sh
# On-phone fallback bootstrap: packages, phonekit clone+build, install,
# then converge via `phonekit bootstrap`. Primary path is Mac-driven:
# `phonekit-mac provision`. Usage: sh bootstrap.sh (no --from needed)
set -eu
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
if [ -f "$ROOT/packages.txt" ]; then
    # shellcheck disable=SC2046 -- intentional word-split of the package list
    pkg install -y $(grep -v '^#' "$ROOT/packages.txt" | grep -v '^$')
fi
if [ ! -d "$HOME/storage/shared" ]; then
    termux-setup-storage
fi
# On-phone cargo build is broken (Termux rustc 1.100.1, see AGENTS.md):
# the Mac cross-compiles and provision drops the artefact at
# $ROOT/phonekit-bin (untracked, never committed; see .gitignore).
if [ ! -f "$ROOT/phonekit-bin" ]; then
    echo "bootstrap.sh: $ROOT/phonekit-bin missing — run phonekit-mac provision from the Mac (cross-compiles + pushes the binary)" >&2
    exit 1
fi
install -m 0755 "$ROOT/phonekit-bin" "$PREFIX/bin/phonekit"
exec phonekit bootstrap --from "$ROOT"
