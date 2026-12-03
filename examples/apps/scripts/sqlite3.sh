#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# shellcheck source=common.sh

# sqlite3: the CLI shell (cache/sqlite3-shell.wasm), built at a fixed version with `wasi-sdk`.
# It is built from the amalgamation source.

source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

SQLITE_URL="https://sqlite.org/2026/sqlite-amalgamation-3540100.zip"
SQLITE_SHA256="0a9c8e34352dad46006aa82836d5383bff9dc6bc9ce5a60553c05aa30e6ad1f9"
SQLITE_DIR="sqlite-amalgamation-3540100"
SQLITE_CFLAGS=(
  -O2
  -D_WASI_EMULATED_PROCESS_CLOCKS -lwasi-emulated-process-clocks
  -D_WASI_EMULATED_SIGNAL -lwasi-emulated-signal
  -DSQLITE_NOHAVE_SYSTEM
)
# The stamp covers these inputs, so editing any of them retriggers the build:
# - the source checksum;
# - the `wasm-opt` version and the toolchain token.
sqlite_key="$SQLITE_SHA256 wasm-opt:$(wasm_opt_version) $(wasi_sdk_stamp)"
sqlite_stamp="cache/sqlite3.src-sha256"
if is_cached "$sqlite_stamp" "$sqlite_key" cache/sqlite3-shell.wasm; then
  echo "sqlite3: cached"
  exit 0
fi

require_wasi_sdk sqlite3
require_tool sqlite3 unzip
require_tool sqlite3 wasm-opt "install binaryen (e.g. brew install binaryen) to preprocess the sqlite3 apps"

echo "sqlite3: fetching $SQLITE_URL"
new_tmpdir
fetch_verified "$SQLITE_URL" "$SQLITE_SHA256" "$tmp/sqlite.zip"
unzip -q "$tmp/sqlite.zip" -d "$tmp"
# --strip-debug drops the DWARF `wasm-opt` cannot parse.
# The shell build adds `src/sqlite3_shell_wasi_compat.c`.
# That file is a `getpid` stand-in shell.c's debug path links.
# Its header comment states why the engine needs none.
echo "sqlite3: building sqlite3-shell.wasm (wasi-sdk clang)"
wasi_sdk_clang "${SQLITE_CFLAGS[@]}" -Wl,--strip-debug \
  "$tmp/$SQLITE_DIR/sqlite3.c" "$tmp/$SQLITE_DIR/shell.c" src/sqlite3_shell_wasi_compat.c \
  -o cache/sqlite3-shell.wasm

echo "sqlite3: wasm-opt -O2"
wasm_opt_inplace cache/sqlite3-shell.wasm

write_stamp "$sqlite_stamp" "$sqlite_key"
echo "sqlite3: -> cache/sqlite3-shell.wasm"
