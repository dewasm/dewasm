# Memory is sparse, so growing it only moves the size.
# The result is the old size in pages, or 2^32 - 1 past the limit `Rt_MX`.
function Rt_MemGrow(d,  pages) {
  pages = Rt_MS / 65536
  if (pages + d > Rt_MX) return 4294967295
  Rt_MS += d * 65536
  return pages
}
