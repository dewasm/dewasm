# `>>` is a logical shift; a negative value is shifted as its complement, then complemented back.
def Rt_I64ShrS(a: number, b: number): number
  return a >= 0 ? a >> b : invert(invert(a) >> b)
enddef
