# requires: rt/oob
# Memory is an array of 32-bit words, least significant byte first.
# The word at A, which need not be a multiple of 4.
# An unaligned word is the high bytes of one word and the low bytes of the next.
def rt_rd32($M; $a):
  ($a % 4) as $r
  | .[$M][$a / 4] as $w
  | .[$M][$a / 4 + 1] as $v
  | if $w == null or ($r != 0 and $v == null) then rt_oob
    elif $r == 0 then $w
    else [1, 256, 65536, 16777216][$r] as $p | ($w / $p | floor) + ($v % $p) * (4294967296 / $p)
    end;
