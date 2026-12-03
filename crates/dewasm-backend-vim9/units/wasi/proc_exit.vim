def Rt_Wasi_proc_exit(code: number)
  throw 'wasm exit: ' .. code
enddef
