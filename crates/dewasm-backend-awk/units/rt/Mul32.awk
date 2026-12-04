# The low 32 bits of A * B for i32s A and B.
# The product can reach 2^64, past the 2^53 a double holds exactly, so B is split in halves.
function Rt_Mul32(a, b,  b0) {
  b0 = b % 65536
  return (a * ((b - b0) / 65536) % 65536 * 65536 + a * b0) % 4294967296
}
