# requires: rt/clz32
def rt_i64clz: [0, if .[0] == 0 then 32 + (.[1] | rt_clz32) else .[0] | rt_clz32 end];
