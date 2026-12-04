# [A, N] shifted right by N in [0, 64), unsigned.
def rt_i64shru:
  .[0] as [$h, $l]
  | .[1] as $n
  | if $n == 0 then [$h, $l]
    elif $n >= 32 then [0, ($h / pow(2; $n - 32) | floor)]
    else [($h / pow(2; $n) | floor), ($l / pow(2; $n) | floor) + ($h % pow(2; $n)) * pow(2; 32 - $n)]
    end;
