function Rt_Ext16S32(a) {
  a %= 65536
  return a >= 32768 ? a + 4294901760 : a
}
