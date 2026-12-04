# [A, N] shifted left by N in [0, 64).
def rt_i64shl:
  .[0] as [$h, $l]
  | .[1] as $n
  | if $n == 0 then [$h, $l]
    elif $n >= 32 then [($l % pow(2; 64 - $n)) * pow(2; $n - 32), 0]
    else
      [($h % pow(2; 32 - $n)) * pow(2; $n) + ($l / pow(2; 32 - $n) | floor),
       ($l % pow(2; 32 - $n)) * pow(2; $n)]
    end;
