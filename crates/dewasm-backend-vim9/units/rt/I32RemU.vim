# requires: rt/Trap
def Rt_I32RemU(a: number, b: number): number
  if b == 0
    Rt_Trap('integer divide by zero')
  endif
  return a % b
enddef
