my $inst = Libpcap->new({});
$inst->invoke('_initialize');
my $mem = $inst->{memory};

my $cstr = sub {
    my ($s) = @_;
    my $b = $s . "\0";
    my $p = $inst->invoke('malloc', length($b));
    $mem->init($p, $b, 0, length($b));
    return $p;
};

my $prog = $inst->invoke('compile_filter', $cstr->($ARGV[0]), 1, 65535);
die 'compile failed' unless $prog != 0;
my $n = $mem->i32_load($prog);
for my $i (0 .. $n - 1) {
    my $base = $prog + 4 + $i * 8;
    my $code = unpack('v', substr($mem->{data}, $base, 2));
    my $jt = unpack('C', substr($mem->{data}, $base + 2, 1));
    my $jf = unpack('C', substr($mem->{data}, $base + 3, 1));
    my $k = $mem->i32_load($base + 4);
    print "$code $jt $jf $k\n";
}
$inst->invoke('free', $prog);
