# requires: rt/Exp2, rt/Negative
# The f32 bit pattern of a double that holds an f32 value.
# Every NaN is the positive quiet one, as in `Rt_F64Bits`.
def Rt_F32Bits(x: float): number
  if isnan(x)
    return 0x7fc00000
  endif
  var a = abs(x)
  var b = 0
  if a == Rt_INF
    b = 0x7f800000
  elseif a < 1.1754943508222875e-38
    b = float2nr(a * pow(2.0, 149))
  else
    var e = Rt_Exp2(a)
    b = ((e + 127) << 23) + float2nr((a / pow(2.0, e) - 1.0) * 8388608.0)
  endif
  return Rt_Negative(x) ? or(b, 0x80000000) : b
enddef
