# The i32 of a byte read as signed.
def rt_ext8s: if . >= 128 then . + 4294967040 else . end;
