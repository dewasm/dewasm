def Rt_SatS32(x: float): number
  if isnan(x)
    return 0
  endif
  if x <= -2147483648.0
    return 0x80000000
  endif
  if x >= 2147483647.0
    return 0x7fffffff
  endif
  return and(float2nr(x), 0xffffffff)
enddef
