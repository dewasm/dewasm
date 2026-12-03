# requires: rt/S32, rt/Trap
# Integer `%` takes the sign of the dividend, as wasm's signed remainder does.
def Rt_I32RemS(a: number, b: number): number
  if b == 0
    Rt_Trap('integer divide by zero')
  endif
  return and(Rt_S32(a) % Rt_S32(b), 0xffffffff)
enddef
