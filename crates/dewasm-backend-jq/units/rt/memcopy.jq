# requires: rt/getbytes, rt/putbytes, rt/oob
# `memory.copy`: `.[7]` holds [M, D, S, N].
# Every source byte is read before any is written, so an overlapping copy is correct.
# When both ends share an alignment, the words between them move as one slice.
# `[] + SLICE` copies the slice, so the memory is not shared while it is written.
def rt_memcopy:
  .[7] as [$M, $d, $s, $n]
  | ((.[$M] | length) * 4) as $size
  | if $s + $n > $size or $d + $n > $size then rt_oob
    elif $n == 0 then .
    elif $d % 4 == $s % 4 then
      ((4 - $d % 4) % 4 | if . > $n then $n else . end) as $h
      | (($n - $h) / 4 | floor) as $nw
      | ($h + 4 * $nw) as $t
      | rt_getbytes($M; $s; $h) as $hb
      | rt_getbytes($M; $s + $t; $n - $t) as $tb
      | (($s + $h) / 4) as $sw
      | ([] + .[$M][$sw:$sw + $nw]) as $mid
      | rt_putbytes($M; $d; $hb)
      | (if $nw > 0 then
           (($d + $h) / 4) as $dw | setpath([$M, {"start": $dw, "end": ($dw + $nw)}]; $mid)
         else . end)
      | rt_putbytes($M; $d + $t; $tb)
    else rt_getbytes($M; $s; $n) as $b | rt_putbytes($M; $d; $b)
    end;
