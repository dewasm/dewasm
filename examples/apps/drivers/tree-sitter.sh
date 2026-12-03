P=treesitter_

# Call an export, failing loud on a trap (the drive is a straight line: any
# trap means the case is broken, not that the guest reported an error).
capi_call() {
  "${P}invoke" "$@" || { echo "$1 failed (status $?): ${TRAP_MSG-}" >&2; exit 1; }
}

# Copy a string into freshly allocated guest memory with a NUL terminator and
# return the pointer in R0. Character codes come from printf's leading-quote
# form (`printf '%d' "'c"`), the byte array then goes in through `mem_init`,
# the same runtime helper an active data segment uses.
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

# Read the NUL-terminated C string at a guest pointer back into CSTR. An unset
# memory index reads as 0 in arithmetic, i.e. as the terminator. The bytes are
# turned back into text through a `\xNN` printf format, the same reconstruction
# the bundled fd_write unit uses.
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
