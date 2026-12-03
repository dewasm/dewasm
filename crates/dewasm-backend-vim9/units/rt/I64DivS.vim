# requires: rt/Trap
def Rt_I64DivS(a: number, b: number): number
  if b == 0
    Rt_Trap('integer divide by zero')
  endif
  if a == v:numbermin && b == -1
    Rt_Trap('integer overflow')
  endif
  return a / b
enddef
