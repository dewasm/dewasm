# requires: rt/s32
# `use integer` makes >> an arithmetic (sign-extending) shift.
# The count arrives reduced to 0..31.
sub i32_shr_s {
    my $sa = Rt::s32($_[0]);
    return (do { use integer; $sa >> $_[1] }) & 0xFFFFFFFF;
}
