# Truncate X toward zero.
# A NaN, an infinity, and every double of 2^52 or more stay as they are.
# The integer part of -X keeps the sign of a zero result: `int` of a negative may not.
function Rt_Trunc(x) {
  if (!(x > -4503599627370496 && x < 4503599627370496)) return x
  return x < 0 ? -int(-x) : int(x)
}
