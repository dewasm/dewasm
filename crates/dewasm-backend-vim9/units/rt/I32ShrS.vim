# `>>` is a logical shift; a negative value is shifted as its complement, then complemented back.
def Rt_I32ShrS(a: number, b: number): number
  if a < 0x80000000
    return a >> b
  endif
  return xor(xor(a, 0xffffffff) >> b, 0xffffffff)
enddef
