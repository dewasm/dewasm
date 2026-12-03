#!/usr/bin/env bash
# Build (if needed) and run the DOOM frontend in a new Emacs window.
# `./run.sh --smoke` runs the headless self-check in `emacs --batch` instead.
# $EMACS names the Emacs to use, `emacs` when unset.
set -euo pipefail
cd "$(dirname "$0")"

EMACS="${EMACS:-emacs}"
export EMACS

./build.sh
if [[ "${1:-}" == --smoke ]]; then
  exec "$EMACS" --batch -Q -L . -l main -f doom-play-smoke
fi
# An Emacs window on macOS starts in the home directory, so the paths here are absolute.
exec "$EMACS" -Q --chdir "$PWD" -L "$PWD" -l main -f doom-play
