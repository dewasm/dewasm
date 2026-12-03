# The f32 value of a 32-bit pattern, as a double; a NaN loses its payload and its sign.
def Rt_F32FromBits(b: number): float
  var e = and(b >> 23, 0xff)
  var f = and(b, 0x7fffff)
  var v = 0.0
  if e == 0xff
    return f == 0 ? (b >= 0x80000000 ? Rt_NINF : Rt_INF) : Rt_NAN
  elseif e == 0
    v = f * pow(2.0, -149)
  else
    v = (f + 0x800000) * pow(2.0, e - 150)
  endif
  return b >= 0x80000000 ? -v : v
enddef
