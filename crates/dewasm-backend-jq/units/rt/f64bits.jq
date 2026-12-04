# The bit pattern of a double, as [HIGH, LOW].
# Every NaN is the positive quiet one, as in `rt_f32bits`.
def rt_f64bits:
  if . != . then [2146959360, 0]
  else
    (if copysign(1; .) < 0 then 2147483648 else 0 end) as $s
    | fabs as $a
    | if $a == infinite then [$s + 2146435072, 0]
      elif $a < 2.2250738585072014e-308 then
        ldexp($a; 1074) as $f | [$s + ($f / 4294967296 | floor), $f % 4294967296]
      else
        ($a | frexp) as [$m, $e]
        | (ldexp($m; 53) - 4503599627370496) as $f
        | [$s + ($e + 1022) * 1048576 + ($f / 4294967296 | floor), $f % 4294967296]
      end
  end;
