# requires: rt/rotl32
# [A, B] rotated right by B modulo 32.
def rt_rotr32: [.[0], 32 - .[1] % 32] | rt_rotl32;
