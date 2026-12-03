# requires: rt/MemCheck, rt/Trap
# Also used for the active data segments while instantiating.
def Rt_MemInit(m: blob, dst: number, data: blob, src: number, n: number)
  if src + n > len(data)
    Rt_Trap('out of bounds memory access')
  endif
  Rt_MemCheck(m, dst, n)
  if n > 0
    m[dst : dst + n - 1] = data[src : src + n - 1]
  endif
enddef
