# requires: rt/store64
def wasi_clock_res_get:
  .[1] as [$M, $id, $ptr]
  | if $id > 3 then setpath([1]; 28) else rt_store64($M; $ptr; [0, 1000]) | setpath([1]; 0) end;
