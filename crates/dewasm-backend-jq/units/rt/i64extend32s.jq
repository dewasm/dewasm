# The i64 of an i32 read as signed.
def rt_i64extend32s: [if . >= 2147483648 then 4294967295 else 0 end, .];
