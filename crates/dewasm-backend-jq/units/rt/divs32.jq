# requires: rt/s32
# The signed quotient of [A, B]; the caller has checked the divisor and the overflow.
# `+ 0` turns the negative zero of a truncated small quotient into 0.
def rt_divs32:
  ((.[0] | rt_s32) / (.[1] | rt_s32) | trunc) | if . < 0 then . + 4294967296 else . + 0 end;
