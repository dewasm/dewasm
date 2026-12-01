# Under YJIT a comparison with a fixnum literal runs inline, but one with the bignum `M64` calls C.
# The `M64` test stays, so an in-range bignum still returns without an allocation.
def m64(x) = (x >= 0 && (x <= 0x3fff_ffff_ffff_ffff || x <= M64)) ? x : (x & M64)
