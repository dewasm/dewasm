# requires: rt/StoreI32, rt/MemInit
# Store the NUL-terminated bytes of STRINGS at BUF and their addresses at PTRS.
def Rt_Wasi_StringListGet(strings: list<string>, ptrs: number, buf: number): number
  var p = ptrs
  var b = buf
  for s in strings
    var bytes = str2blob([s]) + 0z00
    Rt_StoreI32(Rt_wasi_mem, p, b)
    Rt_MemInit(Rt_wasi_mem, b, bytes, 0, len(bytes))
    p += 4
    b += len(bytes)
  endfor
  return 0
enddef
