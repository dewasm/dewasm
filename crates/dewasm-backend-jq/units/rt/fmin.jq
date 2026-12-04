# The minimum of [A, B]: wasm orders -0 below +0, and a NaN operand gives a NaN.
def rt_fmin:
  .[0] as $a
  | .[1] as $b
  | if $a != $a or $b != $b then nan
    elif $a < $b then $a
    elif $b < $a then $b
    elif copysign(1; $a) < 0 then $a
    else $b
    end;
