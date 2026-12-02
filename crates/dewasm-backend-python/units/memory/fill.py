def fill(self, dst, val, length):
    dst &= 0xFFFFFFFF
    length &= 0xFFFFFFFF
    self.check(dst, length)
    if length == 0:
        return
    self.data[dst:dst + length] = bytes([val & 0xFF]) * length
