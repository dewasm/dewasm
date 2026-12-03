def Rt_I64Rotr(a: number, b: number): number
  var k = and(b, 63)
  return k == 0 ? a : or(a >> k, a << (64 - k))
enddef
