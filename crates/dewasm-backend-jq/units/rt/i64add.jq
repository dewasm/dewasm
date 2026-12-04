# The sum of [A, B] for i64 pairs [HIGH, LOW], modulo 2^64.
def rt_i64add:
  (.[0][1] + .[1][1]) as $l
  | [(.[0][0] + .[1][0] + (if $l >= 4294967296 then 1 else 0 end)) % 4294967296, $l % 4294967296];
