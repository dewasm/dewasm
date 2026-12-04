# requires: rt/putbytes, rt/fillarr, rt/oob
# `memory.fill`: `.[7]` holds [M, D, V, N].
def rt_memfill:
  .[7] as [$M, $d, $v, $n]
  | if $d + $n > (.[$M] | length) * 4 then rt_oob
    elif $n == 0 then .
    else
      ($v % 256) as $b
      | ((4 - $d % 4) % 4 | if . > $n then $n else . end) as $h
      | (($n - $h) / 4 | floor) as $nw
      | rt_putbytes($M; $d; rt_fillarr($b; $h))
      | (if $nw > 0 then
           (($d + $h) / 4) as $dw
           | setpath([$M, {"start": $dw, "end": ($dw + $nw)}]; rt_fillarr($b * 16843009; $nw))
         else . end)
      | rt_putbytes($M; $d + $h + 4 * $nw; rt_fillarr($b; $n - $h - 4 * $nw))
    end;
