# requires: rt/putbytes, rt/oob
# `memory.init`: `.[7]` holds [M, SEG, D, S, N]; slot SEG is an array of bytes.
# Active data segments go through it too, so a segment past the end traps.
def rt_meminit:
  .[7] as [$M, $seg, $d, $s, $n]
  | if $s + $n > (.[$seg] | length) or $d + $n > (.[$M] | length) * 4 then rt_oob
    elif $n == 0 then .
    else rt_putbytes($M; $d; .[$seg][$s:$s + $n])
    end;
