def fill(dst, val, len)
  dst &= M32
  len &= M32
  check(dst, len)
  return if len == 0
  @buffer.clear(val & 0xff, dst, len)
end
