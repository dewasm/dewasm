# requires: rt/Trap
# The direction of the loop keeps an overlapping copy within one table correct.
def Rt_TableCopy(dt: list<any>, st: list<any>, dst: number, src: number, n: number)
  if src + n > len(st) || dst + n > len(dt)
    Rt_Trap('out of bounds table access')
  endif
  for k in (dst <= src ? range(n) : range(n - 1, 0, -1))
    dt[dst + k] = st[src + k]
  endfor
enddef
