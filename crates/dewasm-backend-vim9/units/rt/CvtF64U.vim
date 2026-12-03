# The double nearest to an unsigned 64-bit word.
# A word at or above 2^63 is halved, keeping its lowest bit as a sticky bit, then doubled.
def Rt_CvtF64U(u: number): float
  if u >= 0
    return u + 0.0
  endif
  return (or(u >> 1, and(u, 1)) + 0.0) * 2.0
enddef
