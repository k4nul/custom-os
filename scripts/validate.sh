#!/usr/bin/env sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$repo_root"

python3 scripts/validate-management.py
python3 scripts/check-doc-links.py
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p custom-os-kernel-core --all-features \
  --target x86_64-unknown-none -- -D warnings
cargo test --workspace --all-targets
scripts/check-examples.sh --graph
