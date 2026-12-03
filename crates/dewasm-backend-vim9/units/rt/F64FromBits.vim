# The double of a 64-bit pattern; a NaN loses its payload and its sign.
# Each product is exact: an integer below 2^53 times a power of two in range.
def Rt_F64FromBits(b: number): float
  var e = and(b >> 52, 0x7ff)
  var f = and(b, 0xfffffffffffff)
  var v = 0.0
  if e == 0x7ff
    return f == 0 ? (b < 0 ? Rt_NINF : Rt_INF) : Rt_NAN
  elseif e == 0
    v = f * pow(2.0, -1074)
  else
    v = (f + 0x10000000000000) * pow(2.0, e - 1075)
  endif
  return b < 0 ? -v : v
enddef
