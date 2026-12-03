# requires: rt/Trap
# Trap unless X truncates into the open interval (LO, HI).
def Rt_TruncCheck(x: float, lo: float, hi: float)
  if isnan(x)
    Rt_Trap('invalid conversion to integer')
  endif
  if x <= lo || x >= hi
    Rt_Trap('integer overflow')
  endif
enddef
