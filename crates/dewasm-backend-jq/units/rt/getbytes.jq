# requires: rt/oob
# The N bytes at A.
def rt_getbytes($M; $a; $n):
  if $n == 0 then []
  elif .[$M][($a + $n - 1) / 4] == null then rt_oob
  else
    .[$M] as $m
    | [range($a; $a + $n) as $i | ($m[$i / 4] / [1, 256, 65536, 16777216][$i % 4] | floor) % 256]
  end;
