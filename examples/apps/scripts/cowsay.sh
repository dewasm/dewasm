#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# shellcheck source=common.sh

# `cowsay`: the classic example of arguments and `stdout`, our C reimplementation of `cowsay`.
# It prints what the original Perl script prints.
# The binary is smaller than the Rust clone the Wasmer registry serves.

source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

fetch_app cowsay \
  "https://github.com/dewasm/cowsay.wasm/releases/download/v0.4.1/cowsay.wasm" \
  6120b9cf914bc74be8c3cb90fe09f0a0f18984b27634c3cf7c42784118e36d7a

# `cowsay-debug`: the same program built with DWARF, for the `--dwarf-line` tests.
fetch_app cowsay-debug \
  "https://github.com/dewasm/cowsay.wasm/releases/download/v0.4.1/cowsay-debug.wasm" \
  196109c9a2178844d9a9aa431538df812a8fd953c69013d143581075a7abb5c4
