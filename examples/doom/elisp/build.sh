#!/usr/bin/env bash
# Regenerate the dewasm-generated DOOM library and byte-compile it with the frontend.
# `doom.el` is ~7.6MB of generated code and is ignored by Git, as is its `doom.elc`.
# So this step has to run before main.el can require it from a clean checkout.
# The library compiles its functions on first use too, but a compiled file loads in 0.1 s.
# $EMACS names the Emacs to use, `emacs` when unset.
set -euo pipefail
cd "$(dirname "$0")"

EMACS="${EMACS:-emacs}"
repo_root="$(cd ../../.. && pwd)"

../../apps/scripts/doom.sh

(
  cd "$repo_root"
  cargo run -q -p dewasm -- \
    examples/apps/cache/doom.wasm \
    --target elisp --mode library --module-name doom \
    -o examples/doom/elisp/doom.el
)

"$EMACS" --batch -Q -L . -f batch-byte-compile doom.el main.el

echo "built $(pwd)/doom.elc and main.elc (run with ./run.sh)"
