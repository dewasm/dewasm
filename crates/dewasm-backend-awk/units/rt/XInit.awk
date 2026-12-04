# `Rt_X[a * 256 + b]` is the bitwise AND of the bytes A and B.
# Each entry is built from the entry of A and B without their lowest bits, made before it.
function Rt_XInit(  a, b) {
  Rt_XI = 1
  for (a = 0; a < 256; a++)
    for (b = 0; b < 256; b++)
      Rt_X[a * 256 + b] = (a % 2) * (b % 2) + 2 * Rt_X[int(a / 2) * 256 + int(b / 2)]
}
