def Rt_SatU32(x: float): number
  if isnan(x) || x <= 0.0
    return 0
  endif
  return x >= 4294967295.0 ? 0xffffffff : float2nr(x)
enddef
