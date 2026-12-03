# requires: rt/Trap
# Also used for the active element segments while instantiating.
def Rt_TableInit(t: list<any>, dst: number, elem: list<any>, src: number, n: number)
  if src + n > len(elem) || dst + n > len(t)
    Rt_Trap('out of bounds table access')
  endif
  for k in range(n)
    t[dst + k] = elem[src + k]
  endfor
enddef
