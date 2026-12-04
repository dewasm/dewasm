# requires: rt/mul32
# The product of [A, B] for i64 pairs, modulo 2^64.
# The low halves multiply in 16-bit pieces, so every partial product stays below 2^53.
def rt_i64mul:
  .[0] as [$ah, $al]
  | .[1] as [$bh, $bl]
  | ($al % 65536) as $a0
  | ($al / 65536 | floor) as $a1
  | ($bl % 65536) as $b0
  | ($bl / 65536 | floor) as $b1
  | ($a0 * $b1 + $a1 * $b0) as $mid
  | ($a0 * $b0 + ($mid % 65536) * 65536) as $t
  | (($t / 4294967296 | floor) + ($mid / 65536 | floor) + $a1 * $b1) as $carry
  | [(([$ah, $bl] | rt_mul32) + ([$al, $bh] | rt_mul32) + $carry) % 4294967296,
     $t % 4294967296];
