# requires: rt/Trap
# `v:numbermin % -1` is not computed: its result 0 is known.
def Rt_I64RemS(a: number, b: number): number
  if b == 0
    Rt_Trap('integer divide by zero')
  endif
  return b == -1 ? 0 : a % b
enddef
