#!/usr/bin/env bash
# Regenerate the dewasm-generated DOOM library, `doom.vim`, which Git ignores.
set -euo pipefail
cd "$(dirname "$0")"

repo_root="$(cd ../../.. && pwd)"

../../apps/scripts/doom.sh

(
  cd "$repo_root"
  cargo run -q -p dewasm -- \
    examples/apps/cache/doom.wasm \
    --target vim9 --mode library --module-name doom \
    -o examples/doom/vim9/doom.vim
)

echo "built $(pwd)/doom.vim (run with ./run.sh)"
