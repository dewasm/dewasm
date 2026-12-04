# The bitwise AND of [A, B, TABLE], byte by byte; TABLE is `rt_andtable`.
def rt_and32:
  .[2] as $t
  | .[0] as $x
  | .[1] as $y
  | $t[($x % 256) * 256 + $y % 256]
    + $t[(($x / 256 | floor) % 256) * 256 + ($y / 256 | floor) % 256] * 256
    + $t[(($x / 65536 | floor) % 256) * 256 + ($y / 65536 | floor) % 256] * 65536
    + $t[($x / 16777216 | floor) * 256 + ($y / 16777216 | floor)] * 16777216;
