# requires: rt/s32
# [A, N] shifted right by N in [0, 32), signed.
def rt_shrs32: (.[0] | rt_s32) / pow(2; .[1]) | floor | if . < 0 then . + 4294967296 else . end;
