def Rt_Load16(m: blob, a: number): number
  return m[a] + (m[a + 1] << 8)
enddef
