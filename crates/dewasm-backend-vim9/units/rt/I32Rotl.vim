def Rt_I32Rotl(a: number, b: number): number
  var k = and(b, 31)
  return k == 0 ? a : and(or(a << k, a >> (32 - k)), 0xffffffff)
enddef
