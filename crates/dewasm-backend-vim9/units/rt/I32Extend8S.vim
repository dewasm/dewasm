def Rt_I32Extend8S(a: number): number
  var x = and(a, 0xff)
  return x >= 0x80 ? or(x, 0xffffff00) : x
enddef
