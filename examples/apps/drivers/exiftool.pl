my $inst = Zeroperl->new(
    { 'env' => { 'call_host_function' => sub { 0 } } },
    preopens => {
        '/dev/null' => '/dev/null',
        '/work' => $ARGV[0],
        '/img' => $ARGV[1],
    },
);
$inst->invoke('_initialize');
my $rc = $inst->invoke('zeroperl_init');
die "zeroperl_init rc=$rc" unless $rc == 0;
my $mem = $inst->{memory};

my $exiftool_args = join(', ', map { (my $q = $_) =~ s/([\\'])/\\$1/g; "'$q'" } @ARGV[2 .. $#ARGV]);
my $driver = <<"GUEST_PROGRAM";
BEGIN { *CORE::GLOBAL::exit = sub (;\$) { die "zeroperl_exit\\n" }; }
\@ARGV = ($exiftool_args);
\$0 = '/work/exiftool';
do '/work/exiftool';
GUEST_PROGRAM
my $bytes = $driver . "\0";
my $ptr = $inst->invoke('malloc', length($bytes));
$mem->init($ptr, $bytes, 0, length($bytes));
$inst->invoke('zeroperl_eval', $ptr, 0, 0, 0);
$inst->invoke('zeroperl_flush');
