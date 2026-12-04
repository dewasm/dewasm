function Rt_Ext8S64(lo) {
  lo %= 256
  Rt_H = lo >= 128 ? 4294967295 : 0
  return lo >= 128 ? lo + 4294967040 : lo
}
