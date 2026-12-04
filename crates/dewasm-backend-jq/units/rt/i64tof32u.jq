# requires: rt/f32
# The f32 nearest an unsigned i64.
# Past 2^53 the value is first rounded to odd at 53 bits: the dropped low bits set the last bit.
# Then the double to single step cannot round twice in the wrong direction.
def rt_i64tof32u:
  .[0] as $h
  | .[1] as $l
  | if $h < 2097152 then $h * 4294967296 + $l | rt_f32
    else
      pow(2; ($h | frexp | .[1]) - 21) as $p
      | ($l / $p | floor) as $t
      | (if $l % $p != 0 and $t % 2 == 0 then $t + 1 else $t end) as $odd
      | ($h * (4294967296 / $p) + $odd) * $p | rt_f32
    end;
