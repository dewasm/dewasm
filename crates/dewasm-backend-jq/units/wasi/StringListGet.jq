# requires: rt/utf8encode, rt/store32, rt/putbytes
# Store the NUL-terminated bytes of STRINGS at BUF and their addresses at PTRS.
# The world is the state of the `reduce` alone, so jq writes the memory in place.
def wasi_StringListGet($strings; $M; $ptrs; $buf):
  [$strings[] | rt_utf8encode + [0]] as $bs
  | [foreach $bs[] as $b ($buf; . + ($b | length); . - ($b | length))] as $starts
  | reduce range(0; $bs | length) as $i (.;
      rt_store32($M; $ptrs + 4 * $i; $starts[$i]) | rt_putbytes($M; $starts[$i]; $bs[$i]))
  | setpath([1]; 0);
