# The time in nanoseconds: since an unspecified start for clock 1, and since the epoch otherwise.
# `reltime` is a monotonic clock, and `localtime` gives the epoch to whole seconds only.
# So the real time is the monotonic clock plus the offset taken on first use.
def Rt_Wasi_Now(id: number): number
  var mono = float2nr(reltimefloat(reltime()) * 1000000000.0)
  if id == 1
    return mono
  endif
  if !Rt_wasi_epoch_set
    Rt_wasi_epoch_set = true
    Rt_wasi_epoch = localtime() * 1000000000 - mono
  endif
  return mono + Rt_wasi_epoch
enddef
