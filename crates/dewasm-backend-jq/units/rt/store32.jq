# requires: rt/wr32, rt/oob
# A checked 32-bit store for the runtime.
def rt_store32($M; $a; $v): if .[$M][($a + 3) / 4] == null then rt_oob else rt_wr32($M; $a; $v) end;
