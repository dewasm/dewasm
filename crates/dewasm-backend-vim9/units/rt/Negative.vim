# Whether the sign bit of X is set; a zero tells its sign by the infinity it divides 1 into.
# The sign of a NaN cannot be read, so a NaN counts as positive.
def Rt_Negative(x: float): bool
  return x < 0.0 || (x == 0.0 && 1.0 / x < 0.0)
enddef
