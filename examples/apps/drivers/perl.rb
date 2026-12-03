inst = Zeroperl.new(
  { "env" => { "call_host_function" => ->(_, _, _) { 0 } } },
  preopens: { "/dev/null" => "/dev/null" },
)
inst.invoke("_initialize")
rc = inst.invoke("zeroperl_init")
raise "zeroperl_init rc=#{rc}" unless rc.zero?
mem = inst.memory

bytes = "#{ARGV.fetch(0)}\0"
ptr = inst.invoke("malloc", bytes.bytesize)
mem.init(ptr, bytes, 0, bytes.bytesize)
inst.invoke("zeroperl_eval", ptr, 0, 0, 0)
inst.invoke("zeroperl_flush")
