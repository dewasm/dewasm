# requires: rt/Trap
# Unsigned division of two 64-bit words held as signed numbers.
# A divisor of 2^63 or more gives 0 or 1.
# A dividend of 2^63 or more is halved first, and the remainder corrects the quotient.
def Rt_I64DivU(a: number, b: number): number
  if b == 0
    Rt_Trap('integer divide by zero')
  endif
  if b < 0
    return xor(a, v:numbermin) >= xor(b, v:numbermin) ? 1 : 0
  endif
  if a >= 0
    return a / b
  endif
  var q = ((a >> 1) / b) << 1
  var r = a - q * b
  return xor(r, v:numbermin) >= xor(b, v:numbermin) ? q + 1 : q
enddef
