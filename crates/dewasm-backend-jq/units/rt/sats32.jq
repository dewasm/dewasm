# requires: rt/truncs32
def rt_sats32:
  if . != . then 0
  elif . <= -2147483648 then 2147483648
  elif . >= 2147483647 then 2147483647
  else trunc | rt_truncs32
  end;
