# Under YJIT a comparison with a fixnum literal runs inline, but one with a bignum calls C.
def s64(x)
  x <= 0x3fff_ffff_ffff_ffff || x < 0x8000_0000_0000_0000 ? x : x - 0x1_0000_0000_0000_0000
end
