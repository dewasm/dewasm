# requires: rt/i64neg
# The i64 of an integral double whose magnitude is below 2^64.
def rt_f2i64:
  if . < 0 then (. * -1 | rt_f2i64) | rt_i64neg
  else (. / 4294967296 | floor) as $h | [$h, . - $h * 4294967296 + 0]
  end;
