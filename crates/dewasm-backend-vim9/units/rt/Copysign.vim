# requires: rt/Negative
def Rt_Copysign(a: float, b: float): float
  return Rt_Negative(b) ? -abs(a) : abs(a)
enddef
