# requires: rt/i64shl, rt/i64shru
# [A, N] rotated left by N in [0, 64); the two shifted parts share no bit, so they add.
def rt_i64rotl:
  .[0] as $a
  | .[1] as $n
  | if $n == 0 then $a
    else
      ([$a, $n] | rt_i64shl) as $x
      | ([$a, 64 - $n] | rt_i64shru) as $y
      | [$x[0] + $y[0], $x[1] + $y[1]]
    end;
