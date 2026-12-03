# requires: rt/Trap
# A table entry is null or a `[TYPE, FUNCTION]` pair; TYPE is the signature key as a string.
def Rt_TableFunc(t: list<any>, i: number, key: string): func
  if i >= len(t)
    Rt_Trap('undefined element')
  endif
  var e = t[i]
  if type(e) != v:t_list
    Rt_Trap('uninitialized element')
  endif
  if e[0] != key
    Rt_Trap('indirect call type mismatch')
  endif
  return e[1]
enddef
