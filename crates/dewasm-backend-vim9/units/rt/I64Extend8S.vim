def Rt_I64Extend8S(a: number): number
  var x = and(a, 0xff)
  return x >= 0x80 ? x - 0x100 : x
enddef
