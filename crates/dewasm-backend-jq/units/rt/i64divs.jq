# requires: rt/i64divmodu, rt/i64neg
# The signed quotient of [A, B]; the caller has checked the divisor and the overflow.
def rt_i64divs:
  (.[0][0] >= 2147483648) as $na
  | (.[1][0] >= 2147483648) as $nb
  | [(.[0] | if $na then rt_i64neg else . end), (.[1] | if $nb then rt_i64neg else . end)]
  | rt_i64divmodu
  | .[0]
  | if $na != $nb then rt_i64neg else . end;
