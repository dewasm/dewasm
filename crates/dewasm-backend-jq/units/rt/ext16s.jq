# The i32 of a 16-bit value read as signed.
def rt_ext16s: if . >= 32768 then . + 4294901760 else . end;
