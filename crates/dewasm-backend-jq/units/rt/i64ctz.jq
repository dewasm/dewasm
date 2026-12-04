# requires: rt/ctz32
def rt_i64ctz: [0, if .[1] == 0 then 32 + (.[0] | rt_ctz32) else .[1] | rt_ctz32 end];
