# requires: rt/wr8, rt/oob
# Write the bytes B at A.
# The whole words in the middle go in as one slice, which jq writes in place.
def rt_putbytes($M; $a; $b):
  ($b | length) as $n
  | if $n == 0 then .
    elif .[$M][($a + $n - 1) / 4] == null then rt_oob
    else
      ((4 - $a % 4) % 4 | if . > $n then $n else . end) as $h
      | (($n - $h) / 4 | floor) as $nw
      | reduce range(0; $h) as $k (.; rt_wr8($M; $a + $k; $b[$k]))
      | if $nw > 0 then
          (($a + $h) / 4) as $w0
          | setpath([$M, {"start": $w0, "end": ($w0 + $nw)}];
              [range(0; $nw) as $j
               | ($h + 4 * $j) as $o
               | $b[$o] + $b[$o + 1] * 256 + $b[$o + 2] * 65536 + $b[$o + 3] * 16777216])
        else .
        end
      | reduce range($h + 4 * $nw; $n) as $k (.; rt_wr8($M; $a + $k; $b[$k]))
    end;
