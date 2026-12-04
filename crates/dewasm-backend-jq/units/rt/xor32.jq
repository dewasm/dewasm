# requires: rt/and32
# The bitwise XOR of [A, B, TABLE]: the sum less twice the bits both hold.
def rt_xor32: .[0] + .[1] - 2 * rt_and32;
