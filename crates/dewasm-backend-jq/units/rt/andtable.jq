# The AND of every pair of bytes A and B, at A * 256 + B.
# It is built from the AND of every pair of 4-bit values, two lookups an entry.
def rt_andtable:
  [range(0; 256) as $i
   | ($i / 16 | floor) as $a
   | ($i % 16) as $b
   | reduce (1, 2, 4, 8) as $p
       (0; if ($a / $p | floor) % 2 == 1 and ($b / $p | floor) % 2 == 1 then . + $p else . end)]
  as $n
  | [range(0; 256) as $a
     | range(0; 256) as $b
     | $n[($a / 16 | floor) * 16 + ($b / 16 | floor)] * 16 + $n[($a % 16) * 16 + $b % 16]];
