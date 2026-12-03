# requires: rt/I64DivU
def Rt_I64RemU(a: number, b: number): number
  return a - Rt_I64DivU(a, b) * b
enddef
