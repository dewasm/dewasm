# requires: rt/rd32, rt/getbytes, rt/store32, rt/utf8decode
# Standard output is kept as chunks of bytes, since jq writes its output only at the end.
# Standard error is written at once, through `stderr`, as text.
def wasi_fd_write:
  .[1] as [$M, $fd, $iovs, $cnt, $nwritten]
  | if $fd != 1 and $fd != 2 then setpath([1]; 8)
    else
      [range(0; $cnt) as $i
       | rt_getbytes($M; rt_rd32($M; $iovs + 8 * $i); rt_rd32($M; $iovs + 8 * $i + 4))[]]
      as $data
      | (if $fd == 1 then setpath([3, "out", (.[3].out | length)]; $data)
         else ($data | rt_utf8decode | stderr) as $_ | .
         end)
      | rt_store32($M; $nwritten; $data | length)
      | setpath([1]; 0)
    end;
