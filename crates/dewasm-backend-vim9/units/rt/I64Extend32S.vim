def Rt_I64Extend32S(a: number): number
  var x = and(a, 0xffffffff)
  return x >= 0x80000000 ? x - 0x100000000 : x
enddef
