# requires: rt/i64rotl
# [A, N] rotated right by N in [0, 64).
def rt_i64rotr: [.[0], (64 - .[1]) % 64] | rt_i64rotl;
