# requires: rt/CvtF32U
# The negation of the lowest word is itself, which read unsigned is its magnitude 2^63.
def Rt_CvtF32S(v: number): float
  return v < 0 ? -Rt_CvtF32U(-v) : Rt_CvtF32U(v)
enddef
