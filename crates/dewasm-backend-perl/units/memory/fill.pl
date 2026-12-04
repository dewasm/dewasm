# wasm reduces each operand modulo 2^32 before the bounds check, so the call site need not.
sub fill {
    my ($self, $dst, $val, $len) = @_;
    $dst &= 0xFFFFFFFF;
    $len &= 0xFFFFFFFF;
    $self->check($dst, $len);
    return if $len == 0;
    substr($self->{data}, $dst, $len, chr($val & 0xFF) x $len);
}
