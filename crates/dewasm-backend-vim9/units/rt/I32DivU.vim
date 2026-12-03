# requires: rt/Trap
def Rt_I32DivU(a: number, b: number): number
  if b == 0
    Rt_Trap('integer divide by zero')
  endif
  return a / b
enddef
