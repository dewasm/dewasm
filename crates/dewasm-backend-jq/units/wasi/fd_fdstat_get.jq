# requires: rt/store32, rt/store64
# Standard input and output are character devices with every right.
def wasi_fd_fdstat_get:
  .[1] as [$M, $fd, $buf]
  | if $fd > 2 then setpath([1]; 8)
    else
      rt_store32($M; $buf; 2)
      | rt_store32($M; $buf + 4; 0)
      | rt_store64($M; $buf + 8; [0, 536870911])
      | rt_store64($M; $buf + 16; [0, 536870911])
      | setpath([1]; 0)
    end;
