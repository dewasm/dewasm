# requires: rt/rd32, rt/putbytes, rt/store32, rt/utf8encode
# Standard input is read whole on first use: jq's `input` is the whole input as one string.
# A run without input, or with no `-R -s`, reads none.
def wasi_fd_read:
  .[1] as [$M, $fd, $iovs, $cnt, $nread]
  | if $fd != 0 then setpath([1]; 8)
    else
      (if .[3].in == null then
         setpath([3, "in"]; (try input catch "") | if type == "string" then rt_utf8encode else [] end)
         | setpath([3, "pos"]; 0)
       else . end)
      | .[3].pos as $start
      | reduce range(0; $cnt) as $i (.;
          rt_rd32($M; $iovs + 8 * $i) as $p
          | rt_rd32($M; $iovs + 8 * $i + 4) as $n
          | .[3].pos as $pos
          | ((.[3].in | length) - $pos) as $avail
          | (if $n < $avail then $n else $avail end) as $k
          | if $k > 0 then rt_putbytes($M; $p; .[3].in[$pos:$pos + $k]) | setpath([3, "pos"]; $pos + $k)
            else .
            end)
      | rt_store32($M; $nread; .[3].pos - $start)
      | setpath([1]; 0)
    end;
