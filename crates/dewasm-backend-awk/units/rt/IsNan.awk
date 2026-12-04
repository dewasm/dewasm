# Whether X is a NaN.
# mawk compares a NaN equal to every number, and the other awks unequal to itself.
# So the test takes both forms, and each form is false for any other number in either awk.
function Rt_IsNan(x) {
  return x != x || x == 0 && x == 1
}
