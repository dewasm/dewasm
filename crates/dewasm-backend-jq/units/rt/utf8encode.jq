# The UTF-8 bytes of a string.
def rt_utf8encode:
  [explode[]
   | if . < 128 then .
     elif . < 2048 then 192 + (. / 64 | floor), 128 + . % 64
     elif . < 65536 then 224 + (. / 4096 | floor), 128 + (. / 64 | floor) % 64, 128 + . % 64
     else
       240 + (. / 262144 | floor), 128 + (. / 4096 | floor) % 64,
       128 + (. / 64 | floor) % 64, 128 + . % 64
     end];
