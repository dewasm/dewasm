# The source positions of `$error`'s frames in the generated file at `$path`, innermost first.
# `record_trap_frames` records the frames.
# A frame takes the nearest `# file:line` marker above it in its own function.
# No line of a function body is at column 0, so a `sub` line or a line at column 0 ends the search.
# A frame with no marker there, such as one in this runtime, is left out.
sub source_trace {
    my ($error, $path) = @_;
    open(my $fh, '<', $path) or return;
    chomp(my @lines = <$fh>);
    my @trace;
    for my $frame (@{ $error->{frames} || [] }) {
        my ($file, $line, $function) = @$frame;
        next unless $file eq $path;
        $function =~ s/.*:://;
        for (my $i = $line - 1; $i >= 0; $i--) {
            if ($lines[$i] =~ /\A\s+# (.+):(\d+)\z/) {
                push @trace, "    at $function ($1:$2)";
                last;
            }
            last if $lines[$i] =~ /\A(?:\S|\s*sub )/;
        }
    }
    return @trace;
}
