#!/usr/bin/env bash
# Fetches unkernel into the apps cache and builds the network and file sharing modules.
# Every language's `build.sh` runs this, then converts the three modules with dewasm.
set -euo pipefail
cd "$(dirname "$0")"

../apps/scripts/unkernel.sh

for target in wasm32-unknown-unknown wasm32-wasip1; do
  rustup target list --installed 2>/dev/null | grep -qx "$target" || {
    echo "unkernel: the $target target is not installed. Run: rustup target add $target" >&2
    exit 1
  }
done
(cd slirp && cargo build -q --release --target wasm32-unknown-unknown)
(cd kw9p && cargo build -q --release --target wasm32-wasip1)
