# requires: rt/i64divmodu, rt/i64neg
# The signed remainder of [A, B]: it takes the sign of the dividend.
def rt_i64rems:
  (.[0][0] >= 2147483648) as $na
  | (.[1][0] >= 2147483648) as $nb
  | [(.[0] | if $na then rt_i64neg else . end), (.[1] | if $nb then rt_i64neg else . end)]
  | rt_i64divmodu
  | .[1]
  | if $na then rt_i64neg else . end;
