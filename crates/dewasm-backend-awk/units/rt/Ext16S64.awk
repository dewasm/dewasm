function Rt_Ext16S64(lo) {
  lo %= 65536
  Rt_H = lo >= 32768 ? 4294967295 : 0
  return lo >= 32768 ? lo + 4294901760 : lo
}
