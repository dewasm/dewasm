def Rt_I64Extend16S(a: number): number
  var x = and(a, 0xffff)
  return x >= 0x8000 ? x - 0x10000 : x
enddef
