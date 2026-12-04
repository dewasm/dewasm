# N zeros, doubled up to their length: concatenation runs in C, a loop would not.
def rt_zeros($n): if $n <= 0 then [] else [0] | until(length >= $n; . + .) | .[:$n] end;
