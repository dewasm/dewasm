# requires: rt/F32, rt/I64Clz
# The f32 nearest to an unsigned 64-bit word.
# At or above 2^53 the word is first rounded to odd at 53 bits.
# Then the double to single step cannot round twice in the wrong direction.
def Rt_CvtF32U(u: number): float
  if u >= 0 && u < 0x20000000000000
    return Rt_F32(u + 0.0)
  endif
  var sh = 11 - Rt_I64Clz(u)
  var hi = u >> sh
  if hi << sh != u
    hi = or(hi, 1)
  endif
  return Rt_F32(hi * pow(2.0, sh))
enddef
