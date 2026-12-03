# A read past the end of a blob fails with E979, which `Rt_Call` turns into the trap.
def Rt_LoadI32(m: blob, a: number): number
  return m[a] + (m[a + 1] << 8) + (m[a + 2] << 16) + (m[a + 3] << 24)
enddef
