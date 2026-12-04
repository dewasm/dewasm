# The f32 bit pattern of a double that holds an f32 value.
# Every NaN is the positive quiet one: jq reads neither the payload nor the sign of a NaN.
def rt_f32bits:
  if . != . then 2143289344
  else
    (if copysign(1; .) < 0 then 2147483648 else 0 end) as $s
    | fabs as $a
    | if $a == infinite then $s + 2139095040
      elif $a < 1.1754943508222875e-38 then $s + ldexp($a; 149)
      else ($a | frexp) as [$m, $e] | $s + ($e + 126) * 8388608 + ldexp($m; 24) - 8388608
      end
  end;
