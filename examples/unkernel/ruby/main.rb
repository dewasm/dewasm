# Boots the dewasm Ruby conversion of `unkernel.wasm`.
#
# Usage: `ruby main.rb BOOT_DIR [MEMORY_MIB]`
#
# `BOOT_DIR` holds the boot sections that `examples/apps/setup.sh` extracts.
# Console output goes to standard output; standard input feeds the console.
# The host mirrors the JS host of unkernel 0.3.0 (`dist/_chunks/core.mjs`).
# `Fiber#transfer` stands in for JSPI stack switching.

require "io/console"

boot_dir, memory_mib = ARGV
memory_mib = (memory_mib || 128).to_i
require_relative "unkernel_gen"

M32 = 0xffff_ffff
M64 = 0xffff_ffff_ffff_ffff
ENODEV = 19

def neg32(v) = (-v) & M32
def neg64(v) = (-v) & M64

class Console
  # Ctrl-] leaves the session, as in the JavaScript host and telnet.
  CTRL_CLOSE_BRACKET = "\x1d".b
  PROMPT_ENDINGS = ["# ", "$ ", "\u21d2 "].map(&:b)

  attr_reader :queued

  # With a script, standard input is ignored.
  # The script's lines are typed one at a time, each after the shell prints a prompt.
  def initialize(input, script)
    @input = input
    @queued = "".b
    @open = script.nil?
    @script = script&.lines || []
    @tail = "".b
  end

  def on_output(data)
    return if @script.empty?
    @tail = (@tail + data).byteslice(-64, 64) || (@tail + data)
    shown = @tail.gsub(/\e\[[0-9;?]*[A-Za-z]/n, "")
    return unless PROMPT_ENDINGS.any? { |e| shown.end_with?(e) }
    @prompts = (@prompts || 0) + 1
    $stderr.puts "[host] first prompt at #{(Process.clock_gettime(Process::CLOCK_MONOTONIC) - T0).round(2)} s" if @prompts == 1
    @tail = "".b
    @queued << @script.shift
    @typed = true
  end

  attr_reader :input

  def open? = @open

  # Whether a script line was typed since the last call.
  def take_typed
    typed = @typed
    @typed = false
    typed
  end

  # Moves whatever input has arrived into the queue; true when some did.
  def read_available
    chunk = @input.read_nonblock(65536, exception: false)
    case chunk
    when nil then @open = false; false
    when :wait_readable then false
    else
      if @input.tty? && chunk.include?(CTRL_CLOSE_BRACKET)
        $stderr.print "\r\n[host] Ctrl-] pressed, exiting\r\n"
        exit 0
      end
      @queued << chunk
      true
    end
  end

  def take(n)
    @queued.slice!(0, n)
  end
end

class Host
  CLOCK_REALTIME = 0
  EVENTTYPE_CLOCK = 0
  EVENTTYPE_FD_READ = 1
  EVENTTYPE_FD_WRITE = 2
  SUBCLOCK_ABSTIME = 1
  ERRNO_AGAIN = 6
  ERRNO_BADF = 8
  ERRNO_INVAL = 28
  ERRNO_NOENT = 44
  ERRNO_NOTDIR = 54
  ERRNO_ROFS = 69
  IRQ_CONSOLE = 2
  IRQ_NET = 4
  IRQ_VSOCK = 1 << 6
  VSOCK_HEADER = 44

  attr_accessor :inst
  attr_reader :stats

  # `winch` is a pipe that carries a byte for each change of window size, or `nil`.
  def initialize(args:, files:, console:, disks: [], net: nil, share: nil, winch: nil)
    @disks = disks
    @net = net
    @net_rx = []
    @share = share
    @winch = winch
    @console_size = measure_console
    @args = args.map { |a| a.b + "\0" }
    @files = files
    @console = console
    @fds = { 0 => [:stdin], 1 => [:stdout], 2 => [:stderr], 3 => [:dir] }
    @stderr = "".b
    @mono_base = Process.clock_gettime(Process::CLOCK_MONOTONIC, :nanosecond)
    @fibers = {}
    @root = Fiber.current
    @stats = Hash.new(0)
  end

  def import(name) = respond_to?(name) ? method(name) : nil

  def attach(instance)
    @inst = instance
  end

  def buf = @inst.memory.buffer
  def u32(a) = buf.get_value(:u32, a)
  def set_u32(a, v) = buf.set_value(:u32, a, v & M32)
  def u64(a) = buf.get_value(:u64, a)
  def set_u64(a, v) = buf.set_value(:u64, a, v & M64)
  def bytes(a, n) = buf.get_string(a, n)
  def put(a, s) = buf.set_string(s, a)

  def irq_addr = @irq_addr ||= @inst.global_get("wasm_host_irqs")

  def raise_irq(bits)
    set_u32(irq_addr, u32(irq_addr) | bits)
  end

  # Rows in the high half, columns in the low half; `nil` when standard input is no terminal.
  def measure_console
    return nil unless @winch

    rows, cols = $stdin.winsize
    rows.zero? || cols.zero? ? nil : ([rows, 0xffff].min << 16) | [cols, 0xffff].min
  end

  # Waits at most timeout seconds for console input, a window size change, or the network.
  # What arrived is announced to the kernel through the IRQ word; true when anything did.
  def pump(timeout)
    if @console.take_typed
      raise_irq(IRQ_CONSOLE)
      return true
    end
    readers = []
    readers << @console.input if @console.open?
    readers << @winch if @winch
    writers = []
    if @net
      r, w = @net.wanted
      readers.concat(r)
      writers.concat(w)
      t = @net.timeout
      timeout = t if t && t < timeout
    end
    ready =
      if readers.empty? && writers.empty?
        sleep(timeout) if timeout > 0
        nil
      else
        IO.select(readers, writers, nil, timeout)
      end
    got = false
    if ready&.first&.include?(@console.input) && @console.read_available
      raise_irq(IRQ_CONSOLE)
      got = true
    end
    if ready&.first&.include?(@winch)
      @winch.read_nonblock(64, exception: false)
      size = measure_console
      if size && size != @console_size
        @console_size = size
        raise_irq(IRQ_CONSOLE)
        got = true
      end
    end
    got |= deliver(@net.ready(ready ? ready[0] : [], ready ? ready[1] : [])) if @net
    got
  end

  def deliver(frames)
    return false if frames.empty?

    @net_rx.concat(frames)
    raise_irq(IRQ_NET)
    true
  end

  def mono_ns = Process.clock_gettime(Process::CLOCK_MONOTONIC, :nanosecond) - @mono_base
  def clock_ns(id) = id == CLOCK_REALTIME ? Process.clock_gettime(Process::CLOCK_REALTIME, :nanosecond) : mono_ns

  def iovecs(iovs, n)
    (0...n).map { |i| [u32(iovs + 8 * i), u32(iovs + 8 * i + 4)] }
  end

  # wasi_snapshot_preview1

  def args_sizes_get(argc, size)
    set_u32(argc, @args.size)
    set_u32(size, @args.sum(&:bytesize))
    0
  end

  def args_get(argv, out)
    @args.each_with_index do |a, i|
      set_u32(argv + 4 * i, out)
      put(out, a)
      out += a.bytesize
    end
    0
  end

  def clock_time_get(id, _precision, time)
    return ERRNO_INVAL if id > 3
    pump(0) if id != CLOCK_REALTIME
    set_u64(time, clock_ns(id))
    0
  end

  def random_get(ptr, len)
    put(ptr, Random.urandom(len)) if len > 0
    0
  end

  def fd_write(fd, iovs, n, nwritten)
    kind = @fds[fd]&.first
    return ERRNO_BADF unless kind == :stdout || kind == :stderr
    total = 0
    iovecs(iovs, n).each do |p, len|
      next if len.zero?
      data = bytes(p, len)
      if kind == :stdout
        $stdout.write(data)
        $stdout.flush
        @console.on_output(data)
      else
        @stderr = (@stderr + data)[-4096..] || (@stderr + data)
      end
      total += len
    end
    set_u32(nwritten, total)
    0
  end

  def fd_read(fd, iovs, n, nread)
    f = @fds[fd]
    return ERRNO_BADF unless f
    total = 0
    case f.first
    when :stdin
      iovecs(iovs, n).each do |p, len|
        got = @console.take(len)
        put(p, got) unless got.empty?
        total += got.bytesize
        break if got.bytesize < len
      end
      return ERRNO_AGAIN if total.zero? && n > 0
    when :file
      data = f[1]
      iovecs(iovs, n).each do |p, len|
        take = [len, data.bytesize - f[2]].min
        put(p, data.byteslice(f[2], take)) if take > 0
        f[2] += take
        total += take
        break if take < len
      end
    else
      return ERRNO_BADF
    end
    set_u32(nread, total)
    0
  end

  def fd_close(fd)
    return ERRNO_BADF unless @fds[fd]&.first == :file
    @fds.delete(fd)
    0
  end

  def fd_filestat_get(fd, out)
    f = @fds[fd]
    return ERRNO_BADF unless f
    put(out, "\0" * 64)
    type = { file: 4, dir: 3 }.fetch(f.first, 2)
    buf.set_value(:U8, out + 16, type)
    set_u64(out + 24, 1)
    set_u64(out + 32, f[1].bytesize) if f.first == :file
    0
  end

  def fd_prestat_get(fd, out)
    return ERRNO_BADF unless @fds[fd]&.first == :dir
    set_u32(out, 0)
    set_u32(out + 4, 1)
    0
  end

  def fd_prestat_dir_name(fd, path, len)
    return ERRNO_BADF unless @fds[fd]&.first == :dir
    put(path, "/"[0, len])
    0
  end

  def path_open(dirfd, _dirflags, path, path_len, oflags, _rb, _ri, _fdflags, opened)
    return ERRNO_BADF unless @fds[dirfd]
    return ERRNO_NOTDIR unless @fds[dirfd].first == :dir
    return ERRNO_ROFS if oflags & 9 != 0
    name = bytes(path, path_len).sub(%r{\A(\.?/)+}, "")
    data = @files[name]
    return ERRNO_NOENT unless data
    return ERRNO_NOTDIR if oflags & 2 != 0
    fd = 4
    fd += 1 while @fds.key?(fd)
    @fds[fd] = [:file, data, 0]
    set_u32(opened, fd)
    0
  end

  def subscriptions(inp, n)
    (0...n).map do |i|
      b = inp + 48 * i
      sub = { userdata: u64(b), tag: buf.get_value(:U8, b + 8) }
      if sub[:tag] == EVENTTYPE_CLOCK
        sub[:clock] = u32(b + 16)
        timeout = u64(b + 24)
        abs = buf.get_value(:u16, b + 40) & SUBCLOCK_ABSTIME != 0
        sub[:deadline] = abs ? timeout : clock_ns(sub[:clock]) + timeout
      else
        sub[:fd] = u32(b + 16)
      end
      sub
    end
  end

  def ready(subs)
    subs.filter_map do |s|
      ev = { userdata: s[:userdata], type: s[:tag], error: 0, nbytes: 0 }
      if s[:tag] == EVENTTYPE_CLOCK
        next clock_ns(s[:clock]) >= s[:deadline] ? ev : nil
      end
      f = @fds[s[:fd]]
      if f.nil? || f.first == :dir
        ev[:error] = ERRNO_BADF
      elsif s[:tag] == EVENTTYPE_FD_READ
        case f.first
        when :stdin
          next nil if @console.queued.empty?
          ev[:nbytes] = @console.queued.bytesize
        when :file then ev[:nbytes] = f[1].bytesize - f[2]
        else ev[:error] = ERRNO_BADF
        end
      elsif s[:tag] != EVENTTYPE_FD_WRITE || f.first == :stdin
        ev[:error] = ERRNO_BADF
      end
      ev
    end
  end

  def write_events(out, nevents, events)
    events.each_with_index do |ev, i|
      b = out + 32 * i
      put(b, "\0" * 32)
      set_u64(b, ev[:userdata])
      buf.set_value(:u16, b + 8, ev[:error])
      buf.set_value(:U8, b + 10, ev[:type])
      set_u64(b + 16, ev[:nbytes])
    end
    set_u32(nevents, events.size)
  end

  # The kernel waits here: sleep until a clock deadline passes or console input arrives.
  def poll_oneoff(inp, out, nsubs, nevents)
    return ERRNO_INVAL if nsubs.zero?
    @stats[:idles] += 1
    subs = subscriptions(inp, nsubs)
    loop do
      now = ready(subs)
      unless now.empty?
        write_events(out, nevents, now)
        return 0
      end
      deadlines = subs.select { |s| s[:tag] == EVENTTYPE_CLOCK }.map { |s| s[:deadline] - clock_ns(s[:clock]) }
      wait = deadlines.empty? ? 60.0 : [deadlines.min, 0].max / 1e9
      slept_from = Process.clock_gettime(Process::CLOCK_MONOTONIC)
      got = pump(wait)
      @stats[:idle_s] += Process.clock_gettime(Process::CLOCK_MONOTONIC) - slept_from
      if got
        write_events(out, nevents, ready(subs))
        return 0
      end
    end
  end

  def sched_yield
    @stats[:yields] += 1
    pump(0)
    0
  end

  def proc_exit(code)
    raise Unkernel::Rt::Exit.new(code)
  end

  # unkernel

  # Each kernel task runs on its own fiber, as each runs on its own JSPI stack in the JS host.
  # The value returned to a resumed task is the task it was switched from.
  def wasm_switch_to(prev, nxt, is_new, prev_dead)
    @stats[:switches] += 1
    if prev_dead.zero?
      @fibers[prev] = Fiber.current
    else
      @fibers.delete(prev)
    end
    value =
      if is_new.zero?
        target = @fibers.delete(nxt) or raise "switch to unknown task 0x#{nxt.to_s(16)}"
        target.transfer(prev)
      else
        @fibers.delete(nxt)
        inst = @inst
        root = @root
        fiber = Fiber.new do
          inst.invoke("ret_from_fork", prev, nxt)
          root.transfer([:died, RuntimeError.new("task returned from ret_from_fork")])
        rescue Exception => e # rubocop:disable Lint/RescueException
          root.transfer([:died, e])
        end
        fiber.transfer
      end
    raise value[1] if value.is_a?(Array) && value.first == :died
    value & M64
  end

  def wasm_snapshot_point(_result, _blocker, _free_map, _free_bits) = neg32(16)

  def wasm_dump_stacktrace(out, max)
    s = caller.join("\n").b.byteslice(0, max - 1)
    put(out, s + "\0")
    nil
  end

  def wasm_driver_console_size = @console_size || ((24 << 16) | 80)

  def wasm_driver_fb_init = neg64(ENODEV)
  def wasm_driver_fb_mode = (1024 << 16) | 768
  def wasm_driver_fb_attach(*) = neg32(ENODEV)
  def wasm_driver_virtio_init(_index) = 0
  def wasm_driver_virtio_features(_dev) = 0
  def wasm_driver_virtio_set_features(*) = neg32(ENODEV)
  def wasm_driver_virtio_config(*) = nil
  def wasm_driver_virtio_status(*) = nil
  def wasm_driver_virtio_queue_max(*) = 0
  def wasm_driver_virtio_queue_set(*) = neg32(ENODEV)
  def wasm_driver_virtio_interrupt(_dev) = 0
  def wasm_driver_virtio_notify(*) = nil
  def wasm_driver_serial_init = neg32(ENODEV)
  def wasm_driver_serial_set_signals(*) = nil
  def wasm_driver_serial_status(_port) = 0
  def wasm_driver_serial_read(*) = neg32(ENODEV)
  def wasm_driver_serial_write(*) = neg32(ENODEV)
  def wasm_driver_serial_open(_port) = neg32(ENODEV)
  def wasm_driver_serial_close(_port) = nil
  def wasm_driver_serial_config(*) = nil
  BLOCK_OP_READ = 0
  BLOCK_OP_WRITE = 1
  BLOCK_OP_FLUSH = 2
  BLOCK_F_RO = 1
  BLOCK_F_FLUSH = 2

  def wasm_driver_block_info(dev, info)
    d = @disks[dev] or return neg32(ENODEV)
    set_u64(info, d[:file].size)
    set_u32(info + 8, d[:read_only] ? BLOCK_F_RO : BLOCK_F_FLUSH)
    set_u32(info + 12, 512)
    0
  end

  def wasm_driver_block_reap = 0

  # Every request completes before submit returns, so no request is ever left pending.
  def wasm_driver_block_submit(req)
    dev = u32(req)
    op = u32(req + 4)
    off = u64(req + 8) * 512
    len = u64(req + 16)
    nseg = u32(req + 24)
    d = @disks[dev] or return neg32(ENODEV)
    return neg32(5) if op != BLOCK_OP_FLUSH && off + len > d[:file].size
    segs = (0...nseg).map { |i| [u64(req + 32 + 16 * i), u64(req + 40 + 16 * i)] }
    case op
    when BLOCK_OP_READ
      @stats[:block_reads] += 1
      segs.each do |a, l|
        put(a, d[:file].pread(l, off))
        off += l
      end
    when BLOCK_OP_WRITE
      return neg32(30) if d[:read_only]
      @stats[:block_writes] += 1
      segs.each do |a, l|
        d[:file].pwrite(bytes(a, l), off)
        off += l
      end
    when BLOCK_OP_FLUSH
      d[:file].fsync unless d[:read_only]
    else
      return neg32(95)
    end
    0
  end
  def wasm_driver_shm_init(_size) = neg32(ENODEV)
  def wasm_driver_shm_request(*) = 0
  def wasm_driver_shm_reply(*) = nil
  def wasm_driver_shm_detach(*) = nil
  def wasm_driver_shm_attach(*) = nil
  def wasm_driver_net_init(mac)
    return neg64(1) unless @net

    put(mac, SlirpNet::GUEST_MAC)
    0
  end

  def wasm_driver_net_rx_len
    pump(0) if @net_rx.empty?
    @net_rx.empty? ? 0 : @net_rx.first.bytesize
  end

  def wasm_driver_net_recv(at, max)
    frame = @net_rx.shift or return 0
    put(at, frame.byteslice(0, max)) unless at.zero?
    frame.bytesize
  end

  def wasm_driver_net_send(at, len)
    return neg64(ENODEV) unless @net

    deliver(@net.send_frame(bytes(at, len)))
    len
  end
  def wasm_driver_usb_init = neg32(ENODEV)
  def wasm_driver_usb_port(_slot) = 0
  def wasm_driver_usb_cancel(_slot) = nil
  def wasm_driver_usb_port_op(*) = neg32(ENODEV)
  def wasm_driver_usb_reap(*) = 0
  def wasm_driver_usb_changed = 0
  def wasm_driver_usb_submit(_req) = neg32(ENODEV)
  def wasm_driver_input_init = neg64(ENODEV)
  def wasm_driver_input_read(*) = 0
  def wasm_driver_input_state(_state) = nil
  def wasm_driver_camera_init = neg64(ENODEV)
  def wasm_driver_camera_frame(*) = 0
  def wasm_driver_camera_stream(*) = nil
  def wasm_driver_bt_init = neg32(ENODEV)
  def wasm_driver_bt_status = 0
  def wasm_driver_bt_info(_id) = neg32(ENODEV)
  def wasm_driver_bt_rx_len(_id) = 0
  def wasm_driver_bt_recv(*) = 0
  def wasm_driver_bt_open(_id) = neg32(ENODEV)
  def wasm_driver_bt_close(_id) = nil
  def wasm_driver_bt_send(*) = neg32(ENODEV)
  def wasm_driver_sound_init = neg64(ENODEV)
  def wasm_driver_sound_capture_event(*) = nil
  def wasm_driver_sound_event(*) = nil
  def wasm_driver_sound_read(*) = 0
  def wasm_driver_sound_write(*) = 0
  def wasm_driver_vsock_init(guest_cid, rx_max)
    return neg32(ENODEV) unless @share

    @share.init(guest_cid, rx_max)
    0
  end

  def wasm_driver_vsock_send(header, data, len)
    @share.input(bytes(header, VSOCK_HEADER) + bytes(data, len))
    raise_irq(IRQ_VSOCK) if @share.pending.positive?
    0
  end

  def wasm_driver_vsock_rx_len = @share ? @share.pending : 0

  def wasm_driver_vsock_recv(at, max)
    packet = @share.recv or return 0
    put(at, packet.byteslice(0, max)) unless at.zero?
    packet.bytesize
  end

  # Only a snapshot keeps connections, and this host takes none.
  def wasm_driver_vsock_keep(*) = 0

  def kw_host_jit_caps = 0
  def kw_host_jit_free(_slot) = nil
  def kw_host_jit_compile(*) = neg32(ENODEV)

  def stderr_tail = @stderr
end

boot = ->(name) { File.binread(File.join(boot_dir, name)) }
cmdline = ENV.fetch("UNKERNEL_CMDLINE") { boot.("unkernel.cmdline") }
T0 = Process.clock_gettime(Process::CLOCK_MONOTONIC)
t0 = T0
script = ENV["UNKERNEL_INPUT"]&.gsub("\\n", "\n")
console = Console.new($stdin, script)
disks = ENV.fetch("UNKERNEL_DISKS", "").split(",").map do |spec|
  path, mode = spec.split(":", 2)
  read_only = mode == "ro"
  { file: File.open(path, read_only ? "rb" : "r+b"), read_only: read_only }
end
# `UNKERNEL_NET=1` runs the slirp module.
# `UNKERNEL_FORWARD=8080:80,...` forwards the host's loopback ports.
# `UNKERNEL_SHARE=name=dir[:ro],...` serves directories through the kw9p module.
# The guest mounts one with `kwbox 9p name dir`.
net = nil
unless ENV.fetch("UNKERNEL_NET", "").empty?
  require_relative "net"
  require_relative "slirp_gen"
  forwards = ENV.fetch("UNKERNEL_FORWARD", "").split(",").map { |f| f.split(":").map(&:to_i) }
  net = SlirpNet.new(forwards)
end
share = nil
dirs = ENV.fetch("UNKERNEL_SHARE", "").split(",").filter_map do |spec|
  name, path = spec.split("=", 2)
  next unless path

  read_only = path.end_with?(":ro")
  { name: name, path: read_only ? path.delete_suffix(":ro") : path, read_only: read_only }
end
unless dirs.empty?
  require_relative "net"
  require_relative "kw9p_gen"
  share = Share.new(dirs)
end
raw = script.nil? && $stdin.tty?
winch = nil
if raw
  winch, winch_w = IO.pipe
  Signal.trap("WINCH") { winch_w.write_nonblock(".", exception: false) }
end
host = Host.new(args: ["vmlinux", cmdline], files: { "initrd" => boot.("unkernel.initrd") }, console: console,
                disks: disks, net: net, share: share, winch: winch)
pages = memory_mib * 1024 * 1024 / 65536
memory = Unkernel::Rt::Memory.new(pages, pages)

$stdin.raw! if raw
status = 0
begin
  inst = Unkernel.new({ "env" => { "memory" => memory }, "unkernel" => host, "wasi_snapshot_preview1" => host })
  $stderr.puts "[host] instantiated in #{(Process.clock_gettime(Process::CLOCK_MONOTONIC) - t0).round(2)} s"
  inst.invoke("_start")
  $stderr.puts "[host] _start returned"
  status = 1
rescue Unkernel::Rt::Exit => e
  status = e.code
  reason = e.code == 253 ? "panic: #{host.stderr_tail.strip}" : "halt"
  $stderr.puts "\r\n[host] proc_exit(#{e.code}) #{reason}"
ensure
  $stdin.cooked! if raw
  $stderr.puts "[host] #{(Process.clock_gettime(Process::CLOCK_MONOTONIC) - t0).round(2)} s, stats #{host.stats.transform_values { |v| v.is_a?(Float) ? v.round(2) : v }}"
end
exit status
