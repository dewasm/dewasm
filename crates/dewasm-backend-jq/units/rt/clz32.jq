# The leading zero bits of an i32: `frexp` gives the bit length as its exponent.
def rt_clz32: if . == 0 then 32 else 32 - (frexp | .[1]) end;
