def Rt_S32(a: number): number
  return a >= 0x80000000 ? a - 0x100000000 : a
enddef
