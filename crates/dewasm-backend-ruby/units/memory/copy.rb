def copy(dst, src, len)
  dst &= M32
  src &= M32
  len &= M32
  check(dst, len)
  check(src, len)
  return if len == 0
  @buffer.copy(@buffer, dst, len, src)
end
