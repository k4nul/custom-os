#!/usr/bin/env sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$repo_root"

mode=${1:---graph}
case "$mode" in
  --graph|--build|--boot) ;;
  *)
    echo "usage: scripts/check-examples.sh [--graph|--build|--boot]" >&2
    exit 2
    ;;
esac

for profile in minimal developer agentic; do
  project="examples/$profile"
  cargo run --quiet -p custom-os-cli -- --project "$project" graph --format json >/dev/null
  if [ "$mode" = "--build" ]; then
    cargo run --quiet -p custom-os-cli -- --project "$project" build
  elif [ "$mode" = "--boot" ]; then
    CUSTOM_OS_REQUIRE_QEMU=1 \
      cargo run --quiet -p custom-os-cli -- --project "$project" test
  fi
done
