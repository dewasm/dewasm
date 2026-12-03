# shellcheck shell=bash disable=SC2004
# `run.sh` appends this file to a converted library, so it has no `#!` line.
# Guest memory is an associative array, so its keys need the `$` that SC2004 flags.

P=libpcap_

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

libpcap_init || { echo "init failed" >&2; exit 1; }
capi_call '_initialize'

capi_cstr "$1"
capi_call compile_filter "$R0" 1 65535
prog=$R0
(( prog )) || { echo "compile failed" >&2; exit 1; }
"${P}mem_i32_load" "$P" "$prog" || exit 1
n=$R0
declare -n mem=${P}mem
for (( i = 0; i < n; i++ )); do
  base=$(( prog + 4 + i * 8 ))
  code=$(( mem[$base] | mem[$(( base + 1 ))] << 8 ))
  jt=$(( mem[$(( base + 2 ))] ))
  jf=$(( mem[$(( base + 3 ))] ))
  "${P}mem_i32_load" "$P" $(( base + 4 )) || exit 1
  printf '%d %d %d %d\n' "$code" "$jt" "$jf" "$R0"
done
capi_call free "$prog"
