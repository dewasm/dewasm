# Round a double to single precision, to nearest, ties to even.
# In [2^-126, 2^127) the two subtractions around x * (2^29 + 1) are Veltkamp splitting.
# They round the significand to 24 bits exactly, since a double carries 53 >= 2 * 24 + 2 bits.
# Below 2^-126 the rounding happens at the fixed subnormal exponent 2^-149.
# At or above 2^127 the rounded result can reach 2^128, which is not an f32 but infinity.
def rt_f32:
  if . != . or . == 0 or isinfinite then .
  else
    fabs as $a
    | if $a >= 1.1754943508222875e-38 and $a < 1.7014118346046923e38 then
        (. * 536870913) as $p | $p - ($p - .)
      elif $a < 1.1754943508222875e-38 then
        ldexp(ldexp(.; 149) | nearbyint; -149)
      else
        frexp as [$m, $e]
        | ldexp(ldexp($m; 24) | nearbyint; $e - 24)
        | if fabs >= 3.402823669209385e38 then (if . < 0 then infinite * -1 else infinite end)
          else . end
      end
  end;
