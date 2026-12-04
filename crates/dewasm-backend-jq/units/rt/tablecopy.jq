# requires: rt/toob
# `table.copy`: `.[7]` holds [DT, ST, D, S, N].
# The slice is copied before the write, so an overlapping copy within one table is correct.
def rt_tablecopy:
  .[7] as [$dt, $st, $d, $s, $n]
  | if $s + $n > (.[$st] | length) or $d + $n > (.[$dt] | length) then rt_toob
    elif $n == 0 then .
    else ([] + .[$st][$s:$s + $n]) as $part | setpath([$dt, {"start": $d, "end": ($d + $n)}]; $part)
    end;
