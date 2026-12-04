# requires: rt/oob
# The slow path of a 16-bit load: `.[7]` holds [M, A].
def rt_ld16:
  .[7] as [$M, $a]
  | .[$M][$a / 4] as $w
  | if $w == null then rt_oob
    elif $a % 4 < 3 then ($w / [1, 256, 65536][$a % 4] | floor) % 65536
    else
      .[$M][$a / 4 + 1] as $v
      | if $v == null then rt_oob else ($w / 16777216 | floor) + ($v % 256) * 256 end
    end;
