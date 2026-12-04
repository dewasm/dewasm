# [A, N] shifted left by N in [0, 32).
def rt_shl32: (.[0] % pow(2; 32 - .[1])) * pow(2; .[1]);
