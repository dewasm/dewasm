# [A, B] rotated left by B modulo 32.
def rt_rotl32:
  .[0] as $a
  | (.[1] % 32) as $n
  | if $n == 0 then $a
    else ($a % pow(2; 32 - $n)) * pow(2; $n) + ($a / pow(2; 32 - $n) | floor)
    end;
