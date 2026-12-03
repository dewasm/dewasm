#!/usr/bin/env bash
# Build the DOOM library, then play it in a terminal Vim.
# `./run.sh --smoke` runs the headless self-check instead.
# `$DEWASM_VIM` names another Vim to run.
set -euo pipefail
cd "$(dirname "$0")"

vim="${DEWASM_VIM:-vim}"

./build.sh

if [[ "${1:-}" == "--smoke" ]]; then
  # In Ex mode Vim reads commands from standard input after an error, so it gets none.
  exec "$vim" -N -u NONE -i NONE -n -X -es -S main.vim -- --smoke </dev/null
fi
exec "$vim" -N -u NONE -i NONE -n -S main.vim
