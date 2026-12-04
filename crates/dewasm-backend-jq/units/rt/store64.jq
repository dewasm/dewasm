# requires: rt/wr32, rt/oob
# A checked 64-bit store of [HIGH, LOW] for the runtime.
def rt_store64($M; $a; $v):
  if .[$M][($a + 7) / 4] == null then rt_oob
  else rt_wr32($M; $a; $v[1]) | rt_wr32($M; $a + 4; $v[0])
  end;
