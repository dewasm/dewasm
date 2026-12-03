inst = Zeroperl.new(
  { "env" => { "call_host_function" => ->(_, _, _) { 0 } } },
  preopens: {
    "/dev/null" => "/dev/null",
    "/work" => ARGV.fetch(0),
    "/img" => ARGV.fetch(1),
  },
)
inst.invoke("_initialize")
rc = inst.invoke("zeroperl_init")
raise "zeroperl_init rc=#{rc}" unless rc.zero?
mem = inst.memory

exiftool_args = ARGV.drop(2).map { |a| "'#{a.gsub(/[\\']/) { "\\#{_1}" }}'" }
driver = <<~PERL
BEGIN { *CORE::GLOBAL::exit = sub (;$) { die "zeroperl_exit\\n" }; }
@ARGV = (#{exiftool_args.join(", ")});
$0 = '/work/exiftool';
do '/work/exiftool';
PERL
bytes = "#{driver}\0"
ptr = inst.invoke("malloc", bytes.bytesize)
mem.init(ptr, bytes, 0, bytes.bytesize)
inst.invoke("zeroperl_eval", ptr, 0, 0, 0)
inst.invoke("zeroperl_flush")
