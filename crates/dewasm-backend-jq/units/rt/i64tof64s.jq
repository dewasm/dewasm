# requires: rt/i64neg, rt/i64tof64u
def rt_i64tof64s: if .[0] >= 2147483648 then (rt_i64neg | rt_i64tof64u) * -1 else rt_i64tof64u end;
