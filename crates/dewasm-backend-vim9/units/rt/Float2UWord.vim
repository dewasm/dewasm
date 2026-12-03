# requires: rt/Float2Word
# X truncated to an unsigned 64-bit word, for X in [0, 2^64).
def Rt_Float2UWord(x: float): number
  return x < 9223372036854775808.0 ? float2nr(x)
    : or(float2nr(x - 9223372036854775808.0), v:numbermin)
enddef
