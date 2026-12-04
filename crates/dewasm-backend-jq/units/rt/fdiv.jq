# Division of [A, B]: jq refuses a zero divisor, which IEEE gives an infinity or a NaN.
def rt_fdiv:
  .[0] as $a
  | .[1] as $b
  | if $b != 0 then $a / $b
    elif $a == 0 or $a != $a then nan
    elif ($a < 0) != (copysign(1; $b) < 0) then infinite * -1
    else infinite
    end;
