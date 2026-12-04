# requires: rt/rd32, rt/oob
# The slow path of a 64-bit load: `.[7]` holds [M, A].
def rt_ld64:
  .[7] as [$M, $a]
  | if .[$M][($a + 7) / 4] == null then rt_oob
    else [rt_rd32($M; $a + 4), rt_rd32($M; $a)]
    end;
