# The maximum of [A, B]: wasm orders -0 below +0, and a NaN operand gives a NaN.
def rt_fmax:
  .[0] as $a
  | .[1] as $b
  | if $a != $a or $b != $b then nan
    elif $a > $b then $a
    elif $b > $a then $b
    elif copysign(1; $a) < 0 then $b
    else $a
    end;
