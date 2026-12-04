# requires: rt/f2i64
def rt_sats64:
  if . != . then [0, 0]
  elif . <= -9223372036854775808 then [2147483648, 0]
  elif . >= 9223372036854775808 then [2147483647, 4294967295]
  else trunc | rt_f2i64
  end;
