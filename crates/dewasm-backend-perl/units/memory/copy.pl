# wasm reduces each operand modulo 2^32 before the bounds check, so the call site need not.
# 4-argument `substr` copies the extracted source before replacing, so overlapping ranges are safe.
sub copy {
    my ($self, $dst, $src, $len) = @_;
    $dst &= 0xFFFFFFFF;
    $src &= 0xFFFFFFFF;
    $len &= 0xFFFFFFFF;
    $self->check($dst, $len);
    $self->check($src, $len);
    return if $len == 0;
    substr($self->{data}, $dst, $len, substr($self->{data}, $src, $len));
}
