# shellcheck shell=bash disable=SC2004
# `run.sh` appends this file to a converted library, so it has no `#!` line.
# Guest memory is an associative array, so its keys need the `$` that SC2004 flags.

P=treesitter_

# Call an export, and stop on a trap.
# The driver runs in a straight line, so a trap is a fault and not a guest error.
capi_call() {
  "${P}invoke" "$@" || { echo "$1 failed (status $?): ${TRAP_MSG-}" >&2; exit 1; }
}

# Copy a string with a final NUL byte into new guest memory, and return the pointer in `R0`.
# The byte values come from `printf '%d' "'c"`.
# The bytes then go in through `mem_init`, the runtime unit an active data segment uses.
capi_cstr() {
  local s=$1 i c
  CSTR_BYTES=()
  for (( i = 0; i < ${#s}; i++ )); do
    printf -v c '%d' "'${s:i:1}"
    CSTR_BYTES+=("$c")
  done
  CSTR_BYTES+=(0)
  capi_call malloc "${#CSTR_BYTES[@]}"
  local p=$R0
  "${P}mem_init" "$P" CSTR_BYTES "$p" 0 "${#CSTR_BYTES[@]}" || exit 1
  R0=$p
}

# Read the C string at a guest pointer into `CSTR`.
# An unset memory index reads as 0 in arithmetic, which ends the string.
# A `\xNN` format of `printf` turns the bytes into text, as the `fd_write` unit does.
capi_read_cstr() {
  local -n __m=${P}mem
  local p=$1 b bytes=() fmt
  CSTR=''
  while (( b = __m[$p] )); do
    bytes+=("$b")
    (( p++ ))
  done
  (( ${#bytes[@]} )) || return 0
  printf -v fmt '\\x%02x' "${bytes[@]}"
  # shellcheck disable=SC2059 # The format is the bytes to print.
  printf -v CSTR "$fmt"
}

src=$1
treesitter_init || { echo "init failed" >&2; exit 1; }
capi_call '_initialize'

capi_cstr "$src"
capi_call parse_source "$R0" "${#src}"
tree=$R0
(( tree )) || { echo "parse failed" >&2; exit 1; }
capi_read_cstr "$tree"
printf '%s\n' "$CSTR"
capi_call free "$tree"
