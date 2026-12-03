# A WASI function the bundled WASI lacks: it fails with ENOSYS.
def Rt_Wasi_Enosys(...args: list<any>): number
  return 52
enddef
