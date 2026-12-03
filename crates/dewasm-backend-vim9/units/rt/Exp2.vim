# The exponent e of a positive finite A: 2^e <= A < 2^(e + 1).
# `log` gives an estimate; `pow(2.0, e)` is exact, so the comparisons correct it.
def Rt_Exp2(a: float): number
  var e = float2nr(floor(log(a) / log(2.0)))
  while pow(2.0, e) > a
    e -= 1
  endwhile
  while pow(2.0, e + 1) <= a
    e += 1
  endwhile
  return e
enddef
