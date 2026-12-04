# requires: rt/f2i64
def rt_satu64:
  if . != . or . <= 0 then [0, 0]
  elif . >= 18446744073709551616 then [4294967295, 4294967295]
  else trunc | rt_f2i64
  end;
