# The difference of [A, B] for i64 pairs, modulo 2^64.
def rt_i64sub:
  (.[0][1] - .[1][1]) as $l
  | [(.[0][0] - .[1][0] - (if $l < 0 then 1 else 0 end) + 4294967296) % 4294967296,
     ($l + 4294967296) % 4294967296];
