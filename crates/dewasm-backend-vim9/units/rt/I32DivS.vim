# requires: rt/S32, rt/Trap
# Integer `/` truncates toward zero, as wasm's signed division does.
def Rt_I32DivS(a: number, b: number): number
  if b == 0
    Rt_Trap('integer divide by zero')
  endif
  if a == 0x80000000 && b == 0xffffffff
    Rt_Trap('integer overflow')
  endif
  return and(Rt_S32(a) / Rt_S32(b), 0xffffffff)
enddef
