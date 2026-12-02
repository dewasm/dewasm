#!/usr/bin/env bash
# `convert.sh TARGET KERNEL SLIRP KW9P`: converts the three modules for one language.
# Each name is the module name, and the output path relative to `examples/unkernel`.
# A name and its path are given as `name=path`.
set -euo pipefail
cd "$(dirname "$0")"

target="$1"
shift
repo_root="$(cd ../.. && pwd)"
(cd "$repo_root" && cargo build -q --release -p dewasm)
dewasm="$repo_root/target/release/dewasm"
inputs=(
  ../apps/cache/unkernel.wasm
  slirp/target/wasm32-unknown-unknown/release/slirp.wasm
  kw9p/target/wasm32-wasip1/release/kw9p.wasm
)
for i in 0 1 2; do
  spec="${*:$((i + 1)):1}"
  "$dewasm" "${inputs[$i]}" --target "$target" --mode library \
    --module-name "${spec%%=*}" -o "${spec#*=}"
done
