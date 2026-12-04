function Rt_Ext8S32(a) {
  a %= 256
  return a >= 128 ? a + 4294967040 : a
}
