# requires: rt/Trap
# A write at the length of a blob appends to it, so every store checks its range first.
def Rt_MemCheck(m: blob, a: number, n: number)
  if a + n > len(m)
    Rt_Trap('out of bounds memory access')
  endif
enddef
