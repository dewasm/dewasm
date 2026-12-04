# requires: rt/utf8encode, rt/store32
# Store the count of STRINGS and the size of their NUL-terminated bytes.
def wasi_StringListSizes($strings; $M; $count_ptr; $size_ptr):
  rt_store32($M; $count_ptr; $strings | length)
  | rt_store32($M; $size_ptr; reduce ($strings[] | rt_utf8encode | length + 1) as $n (0; . + $n))
  | setpath([1]; 0);
