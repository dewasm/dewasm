# requires: rt/putbytes
# jq has no source of randomness, so a generator seeded from the clock stands in.
# It is MINSTD: every product stays below 2^47, exact in a double.
def wasi_random_get:
  .[1] as [$M, $buf, $n]
  | (.[3].seed | if . == null then (now * 1000000 | floor) % 2147483646 + 1 else . end) as $seed
  | [limit($n; $seed | recurse(. * 48271 % 2147483647))] as $xs
  | rt_putbytes($M; $buf; [$xs[] | (. / 8388608 | floor) % 256])
  | setpath([3, "seed"]; (if $n == 0 then $seed else $xs[-1] end) * 48271 % 2147483647)
  | setpath([1]; 0);
