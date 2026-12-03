# requires: rt/StoreI32
# Store the count of STRINGS and the size of their NUL-terminated bytes.
def Rt_Wasi_StringListSizes(strings: list<string>, count_ptr: number, size_ptr: number): number
  var size = 0
  for s in strings
    size += len(s) + 1
  endfor
  Rt_StoreI32(Rt_wasi_mem, count_ptr, len(strings))
  Rt_StoreI32(Rt_wasi_mem, size_ptr, size)
  return 0
enddef
