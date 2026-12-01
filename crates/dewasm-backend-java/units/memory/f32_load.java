float f32_load(long addr) { return Float.intBitsToFloat((int) I32.get(d, at(addr, 4))); }
