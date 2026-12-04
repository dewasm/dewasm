# The words of the integer X in (-2^64, 2^64), modulo 2^64: the low word is the result.
# Both words of the magnitude are exact; a negative X is then negated in two's complement.
function Rt_Split64(x,  n, hi, lo) {
  n = x < 0
  if (n) x = -x
  hi = int(x / 4294967296)
  lo = x - hi * 4294967296
  if (!n) {
    Rt_H = hi
    return lo
  }
  Rt_H = (4294967295 - hi + (lo == 0)) % 4294967296
  return (4294967296 - lo) % 4294967296
}
