# requires: rt/MemCheck
# The slice on the right is a copy, so an overlapping range is copied correctly.
def Rt_MemCopy(m: blob, dst: number, src: number, n: number)
  Rt_MemCheck(m, dst, n)
  Rt_MemCheck(m, src, n)
  if n > 0
    m[dst : dst + n - 1] = m[src : src + n - 1]
  endif
enddef
