# The string of UTF-8 bytes; each invalid sequence reads as U+FFFD.
# jq strings hold Unicode text only, so no other bytes can reach its output.
def rt_utf8decode:
  def lead($c):
    if $c < 128 then setpath(["out", (.out | length)]; $c)
    elif $c >= 194 and $c < 224 then .cp = $c - 192 | .need = 1 | .min = 128
    elif $c >= 224 and $c < 240 then .cp = $c - 224 | .need = 2 | .min = 2048
    elif $c >= 240 and $c < 245 then .cp = $c - 240 | .need = 3 | .min = 65536
    else setpath(["out", (.out | length)]; 65533)
    end;
  if length == 0 then ""
  elif max < 128 then implode
  else
    reduce (.[], null) as $c ({"out": [], "cp": 0, "need": 0, "min": 0};
      if $c == null then
        (if .need > 0 then setpath(["out", (.out | length)]; 65533) else . end)
      elif .need > 0 then
        if $c >= 128 and $c < 192 then
          .cp = .cp * 64 + $c - 128
          | .need = .need - 1
          | if .need > 0 then .
            elif .cp < .min or (.cp >= 55296 and .cp < 57344) or .cp > 1114111 then
              setpath(["out", (.out | length)]; 65533)
            else setpath(["out", (.out | length)]; .cp)
            end
        else setpath(["out", (.out | length)]; 65533) | .need = 0 | lead($c)
        end
      else lead($c)
      end)
    | .out
    | implode
  end;
