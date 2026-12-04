# requires: rt/wr32, rt/oob
# The slow path of a 64-bit store: `.[7]` holds [M, A, [HIGH, LOW]].
def rt_st64:
  .[7] as [$M, $a, $v]
  | if .[$M][($a + 7) / 4] == null then rt_oob
    else rt_wr32($M; $a; $v[1]) | rt_wr32($M; $a + 4; $v[0])
    end;
