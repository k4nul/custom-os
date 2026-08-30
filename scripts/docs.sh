#!/usr/bin/env sh
set -eu
repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$repo_root"
cargo xtask docs --output .custom-os/ACTIVE_CONFIGURATION.md
