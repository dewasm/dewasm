# requires: rt/popcnt32
def rt_i64popcnt: [0, (.[0] | rt_popcnt32) + (.[1] | rt_popcnt32)];
