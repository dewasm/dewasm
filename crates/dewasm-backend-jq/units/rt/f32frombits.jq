# The f32 value of a 32-bit pattern, as a double; a NaN loses its payload and its sign.
def rt_f32frombits:
  (if . >= 2147483648 then -1 else 1 end) as $s
  | (. % 2147483648) as $u
  | ($u / 8388608 | floor) as $e
  | ($u % 8388608) as $f
  | if $e == 255 then (if $f == 0 then $s * infinite else nan end)
    elif $e == 0 then $s * ldexp($f; -149)
    else $s * ldexp($f + 8388608; $e - 150)
    end;
