#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# shellcheck source=common.sh

# `cowsay`: the classic example of arguments and `stdout`, our C reimplementation of `cowsay`.
# It prints what the original Perl script prints.
# The binary is smaller than the Rust clone the Wasmer registry serves.

source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

fetch_app cowsay \
  "https://github.com/dewasm/cowsay.wasm/releases/download/v0.4.0/cowsay.wasm" \
  eccdb5f0ce5593592c8de4a45bd33eb8ddf820ecc26cb879e3f68e9947f647ca
