# The signed value of an i32.
def rt_s32: if . >= 2147483648 then . - 4294967296 else . end;
