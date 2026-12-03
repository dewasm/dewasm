my $inst = Zeroperl->new(
    { 'env' => { 'call_host_function' => sub { 0 } } },
    preopens => { '/dev/null' => '/dev/null' },
);
$inst->invoke('_initialize');
my $rc = $inst->invoke('zeroperl_init');
die "zeroperl_init rc=$rc" unless $rc == 0;
my $mem = $inst->{memory};

my $bytes = $ARGV[0] . "\0";
my $ptr = $inst->invoke('malloc', length($bytes));
$mem->init($ptr, $bytes, 0, length($bytes));
$inst->invoke('zeroperl_eval', $ptr, 0, 0, 0);
$inst->invoke('zeroperl_flush');
