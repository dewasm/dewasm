# requires: rt/store64, wasi/Now
def wasi_clock_time_get:
  .[1] as [$M, $id, $precision, $ptr]
  | if $id > 3 then setpath([1]; 28) else rt_store64($M; $ptr; wasi_Now) | setpath([1]; 0) end;
