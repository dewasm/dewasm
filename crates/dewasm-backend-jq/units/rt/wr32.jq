# Write the word V at A, whose words the caller has checked exist.
def rt_wr32($M; $a; $v):
  ($a % 4) as $r
  | if $r == 0 then setpath([$M, $a / 4]; $v)
    else
      [1, 256, 65536, 16777216][$r] as $p
      | (4294967296 / $p) as $q
      | .[$M][$a / 4] as $w
      | .[$M][$a / 4 + 1] as $u
      | setpath([$M, $a / 4]; $w % $p + ($v % $q) * $p)
      | setpath([$M, $a / 4 + 1]; $u - $u % $p + ($v / $q | floor))
    end;
