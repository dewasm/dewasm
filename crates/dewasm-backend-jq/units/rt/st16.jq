# requires: rt/wr8, rt/oob
# The slow path of a 16-bit store: `.[7]` holds [M, A, V].
def rt_st16:
  .[7] as [$M, $a, $v]
  | if .[$M][($a + 1) / 4] == null then rt_oob
    else rt_wr8($M; $a; $v % 256) | rt_wr8($M; $a + 1; ($v / 256 | floor) % 256)
    end;
