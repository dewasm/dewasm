# requires: rt/MemCheck
def Rt_MemFill(m: blob, dst: number, v: number, n: number)
  Rt_MemCheck(m, dst, n)
  if n > 0
    m[dst : dst + n - 1] = repeat(list2blob([and(v, 0xff)]), n)
  endif
enddef
