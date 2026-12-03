# requires: rt/Exp2, rt/Negative
# The bit pattern of a double, as a signed 64-bit word.
# The payload and the sign of a NaN cannot be read, so every NaN is the positive quiet one.
def Rt_F64Bits(x: float): number
  if isnan(x)
    return 0x7ff8000000000000
  endif
  var a = abs(x)
  var b = 0
  if a == Rt_INF
    b = 0x7ff0000000000000
  elseif a < 2.2250738585072014e-308
    b = float2nr(a * pow(2.0, 1022) * pow(2.0, 52))
  else
    var e = Rt_Exp2(a)
    b = ((e + 1023) << 52) + float2nr((a / pow(2.0, e) - 1.0) * 4503599627370496.0)
  endif
  return Rt_Negative(x) ? or(b, v:numbermin) : b
enddef
