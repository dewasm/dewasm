# N copies of V, doubled up to their length as `rt_zeros` does.
def rt_fillarr($v; $n): if $n <= 0 then [] else [$v] | until(length >= $n; . + .) | .[:$n] end;
