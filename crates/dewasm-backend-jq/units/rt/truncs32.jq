# The i32 of an integral double in (-2^31 - 1, 2^31).
def rt_truncs32: if . < 0 then . + 4294967296 else . + 0 end;
