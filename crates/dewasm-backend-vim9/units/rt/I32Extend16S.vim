def Rt_I32Extend16S(a: number): number
  var x = and(a, 0xffff)
  return x >= 0x8000 ? or(x, 0xffff0000) : x
enddef
