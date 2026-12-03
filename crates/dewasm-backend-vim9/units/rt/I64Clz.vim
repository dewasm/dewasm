# A binary search over the halves of the word.
def Rt_I64Clz(a: number): number
  if a < 0
    return 0
  endif
  if a == 0
    return 64
  endif
  var x = a
  var n = 1
  for k in [32, 16, 8, 4, 2, 1]
    if x >> (64 - n - k + 1) == 0
      n += k
    endif
  endfor
  return n - 1
enddef
