# requires: rt/rd32
# The slow path of a 32-bit load: `.[7]` holds [M, A].
def rt_ld32: .[7] as [$M, $a] | rt_rd32($M; $a);
