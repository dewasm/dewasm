# requires: rt/trap
# The `__DIE__` handler a standalone main installs when it maps trap frames to source lines.
# A trap dies with an object, and Perl adds no location to one.
# So the handler adds the call stack of the `die`: one `[file, line, function]` per frame.
# A re-thrown trap keeps the frames of its first `die`.
sub record_trap_frames {
    my ($error) = @_;
    return unless ref($error) && $error->isa('Rt::Trap') && !$error->{frames};
    my @calls;
    for (my $i = 1; my @c = caller($i); $i++) {
        push @calls, [@c[1, 2, 3]];
    }
    # A call's file and line are in the function of the next call that is not an `eval`.
    my @frames;
    for my $i (0 .. $#calls) {
        my ($owner) = grep { $_ ne '(eval)' } map { $_->[2] } @calls[$i + 1 .. $#calls];
        push @frames, [$calls[$i][0], $calls[$i][1], $owner // 'main'];
    }
    $error->{frames} = \@frames;
}
