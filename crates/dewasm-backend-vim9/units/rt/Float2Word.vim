# X truncated to a signed 64-bit word, for X in [-2^63, 2^63).
# `float2nr` gives -2^63 + 1 for -2^63 itself.
def Rt_Float2Word(x: float): number
  return x == -9223372036854775808.0 ? v:numbermin : float2nr(x)
enddef
