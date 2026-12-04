# The double of a 64-bit pattern [HIGH, LOW]; a NaN loses its payload and its sign.
# Each product is exact: an integer below 2^53 times a power of two in range.
def rt_f64frombits:
  .[0] as $h
  | .[1] as $l
  | (if $h >= 2147483648 then -1 else 1 end) as $s
  | ($h % 2147483648) as $u
  | ($u / 1048576 | floor) as $e
  | (($u % 1048576) * 4294967296 + $l) as $f
  | if $e == 2047 then (if $f == 0 then $s * infinite else nan end)
    elif $e == 0 then $s * ldexp($f; -1074)
    else $s * ldexp($f + 4503599627370496; $e - 1075)
    end;
