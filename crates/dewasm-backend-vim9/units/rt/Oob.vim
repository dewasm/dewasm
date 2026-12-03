# requires: rt/Trap
# The index of a store that falls outside the memory: it traps, so it never returns.
def Rt_Oob(): number
  Rt_Trap('out of bounds memory access')
  return 0
enddef
