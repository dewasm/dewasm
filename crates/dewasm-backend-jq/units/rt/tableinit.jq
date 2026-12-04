# requires: rt/toob
# `table.init`: `.[7]` holds [T, E, D, S, N].
# Active element segments go through it too, so a segment past the end traps.
def rt_tableinit:
  .[7] as [$T, $E, $d, $s, $n]
  | if $s + $n > (.[$E] | length) or $d + $n > (.[$T] | length) then rt_toob
    elif $n == 0 then .
    else setpath([$T, {"start": $d, "end": ($d + $n)}]; .[$E][$s:$s + $n])
    end;
