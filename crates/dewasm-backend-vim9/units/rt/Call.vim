# requires: rt/Trap
# Call F, turning the host's own errors into the traps wasm names them.
# A blob read past its end is E979, and a call nested too deep is E132.
def Rt_Call(F: func, args: list<any>): any
  if &maxfuncdepth < 100000
    &maxfuncdepth = 100000
  endif
  try
    return call(F, args)
  catch /^Vim\%((\a\+)\)\=:E979:/
    Rt_Trap('out of bounds memory access')
  catch /^Vim\%((\a\+)\)\=:E132:/
    Rt_Trap('call stack exhausted')
  endtry
  return null
enddef
