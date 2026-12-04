def rt_satu32:
  if . != . or . <= 0 then 0
  elif . >= 4294967295 then 4294967295
  else trunc + 0
  end;
