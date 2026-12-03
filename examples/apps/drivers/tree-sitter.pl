my $inst = Treesitter->new({});
$inst->invoke('_initialize');
my $mem = $inst->{memory};

my $cstr = sub {
    my ($s) = @_;
    my $b = $s . "\0";
    my $p = $inst->invoke('malloc', length($b));
    $mem->init($p, $b, 0, length($b));
    return $p;
};

my $src = $ARGV[0];
my $r = $inst->invoke('parse_source', $cstr->($src), length($src));
die 'parse failed' unless $r != 0;
my $end = index($mem->{data}, "\0", $r);
print $mem->read_string($r, $end - $r), "\n";
$inst->invoke('free', $r);
