# The product of [A, B] modulo 2^32.
# The low half of A times B and the high half's product modulo 2^16 stay below 2^53.
def rt_mul32:
  .[0] as $a
  | .[1] as $b
  | (($a % 65536) * $b + ((($a / 65536 | floor) * $b) % 65536) * 65536) % 4294967296;
