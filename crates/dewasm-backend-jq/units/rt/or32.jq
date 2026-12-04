# requires: rt/and32
# The bitwise OR of [A, B, TABLE]: the sum less the bits both hold.
def rt_or32: .[0] + .[1] - rt_and32;
