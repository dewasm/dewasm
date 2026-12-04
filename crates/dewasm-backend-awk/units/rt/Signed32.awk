# The signed value of the i32 A.
function Rt_Signed32(a) {
  return a >= 2147483648 ? a - 4294967296 : a
}
