# Write the byte B at A, whose word the caller has checked exists.
def rt_wr8($M; $a; $b):
  .[$M][$a / 4] as $w
  | [1, 256, 65536, 16777216][$a % 4] as $p
  | setpath([$M, $a / 4]; $w + ($b - ($w / $p | floor) % 256) * $p);
