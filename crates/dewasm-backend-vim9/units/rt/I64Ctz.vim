# requires: rt/I64Clz
# `and(a, -a)` keeps the lowest set bit, whose position is 63 minus its leading zeros.
def Rt_I64Ctz(a: number): number
  return a == 0 ? 64 : 63 - Rt_I64Clz(and(a, -a))
enddef
