# requires: rt/wr32, rt/oob
# The slow path of a 32-bit store: `.[7]` holds [M, A, V].
# The last byte is checked first, so a store past the end writes nothing.
def rt_st32:
  .[7] as [$M, $a, $v]
  | if .[$M][($a + 3) / 4] == null then rt_oob else rt_wr32($M; $a; $v) end;
