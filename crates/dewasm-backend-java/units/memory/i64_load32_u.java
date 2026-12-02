long i64_load32_u(long addr) { return ((int) I32.get(d, at(addr, 4))) & 0xFFFFFFFFL; }
