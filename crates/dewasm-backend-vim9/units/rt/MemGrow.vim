# Grow the memory M in place, so every module that holds it sees the new size.
# LIMIT is its page limit; a growth Vim cannot allocate fails as wasm allows.
def Rt_MemGrow(m: blob, limit: number, delta: number): number
  var pages = len(m) / 65536
  if pages + delta > limit
    return 0xffffffff
  endif
  if delta > 0
    try
      extend(m, repeat(0z00, delta * 65536))
    catch
      return 0xffffffff
    endtry
  endif
  return pages
enddef
