# The guest's network and shared directories for the Ruby host.
# Both run wasm modules converted by dewasm: slirp for TCP/IP, and kw9p for vsock and 9p.
# The host is one thread, so neither has a thread of its own.
# The host's wait selects on slirp's sockets, then calls the module.

require "socket"

# Runs the slirp module as the guest's network, giving it non-blocking sockets.
class SlirpNet
  GUEST_MAC = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56].pack("C*")
  KIND_TCP = 0
  KIND_UDP = 1
  KIND_ICMP = 2
  M32 = 0xffff_ffff
  M64 = 0xffff_ffff_ffff_ffff
  FAILED = M32
  ERROR = 0xffff_fffe
  IMPORTS = %w[sock_open sock_status sock_send sock_recv sock_shutdown sock_close sock_listen sock_accept].freeze

  # A host socket.
  # A readiness flag is set while the module waits for that readiness.
  Sock = Struct.new(:io, :kind, :status, :want_read, :want_write, :dst)

  def initialize(forwards)
    @socks = {}
    @next_id = 0
    @start = mono_ms
    @deadline = nil
    @inst = Slirp.new({ "slirp_host" => self })
    @buf = @inst.invoke("slirp_buf")
    @inst.invoke("slirp_init", host_resolver, rand(1 << 64), 0)
    forwards.each do |host_port, guest_port|
      next unless @inst.invoke("slirp_forward", host_port, guest_port) == M32

      raise "slirp: cannot listen on 127.0.0.1:#{host_port}"
    end
  end

  def import(name) = IMPORTS.include?(name) ? method(name) : nil

  # Takes a frame the guest sent and returns the frames for the guest.
  def send_frame(frame)
    mem.set_string(frame, @buf)
    @inst.invoke("slirp_input", frame.bytesize)
    run
  end

  # The sockets to wait on, as [readers, writers].
  def wanted
    readers = []
    writers = []
    @socks.each_value do |s|
      readers << s.io if s.want_read
      writers << s.io if s.want_write
    end
    [readers, writers]
  end

  # Seconds until the module is due, or `nil`.
  def timeout = @deadline && ([@deadline - mono_ms, 0].max / 1000.0)

  # Takes what the wait found ready; returns the frames for the guest.
  def ready(readers, writers)
    any = false
    @socks.each_value do |s|
      if s.want_read && readers.include?(s.io)
        s.want_read = false
        any = true
      end
      next unless s.want_write && writers.include?(s.io)

      s.want_write = false
      any = true
      next unless s.status.zero?

      ok = s.io.getsockopt(:SOCKET, :ERROR).int.zero?
      s.status = ok ? 1 : FAILED
      s.want_read = ok
    end
    any || (@deadline && mono_ms >= @deadline) ? run : []
  end

  def sock_open(kind, ip, port)
    addr = [ip].pack("N").unpack("C4").join(".")
    sockaddr = Socket.sockaddr_in(port, addr)
    s =
      case kind
      when KIND_TCP
        io = Socket.new(:INET, :STREAM)
        io.setsockopt(:TCP, :NODELAY, 1)
        if io.connect_nonblock(sockaddr, exception: false) == :wait_writable
          Sock.new(io, kind, 0, false, true)
        else
          Sock.new(io, kind, 1, true, false)
        end
      when KIND_UDP
        io = Socket.new(:INET, :DGRAM)
        io.connect(sockaddr)
        Sock.new(io, kind, 1, true, false)
      when KIND_ICMP
        # An unprivileged ICMP socket; it may see replies meant for others, so `dst` filters them.
        io = Socket.new(:INET, :DGRAM, Socket::IPPROTO_ICMP)
        Sock.new(io, kind, 1, true, false, addr)
      else
        return FAILED
      end
    add(s)
  rescue SystemCallError
    io&.close
    FAILED
  end

  def sock_listen(port)
    add(Sock.new(TCPServer.new("127.0.0.1", port), :listener, 1, true, false))
  rescue SystemCallError
    FAILED
  end

  def sock_accept(h)
    s = @socks[h]
    c = s.io.accept_nonblock(exception: false)
    if c == :wait_readable
      s.want_read = true
      return FAILED
    end
    c.setsockopt(:TCP, :NODELAY, 1)
    add(Sock.new(c, KIND_TCP, 1, true, false))
  end

  def sock_status(h) = @socks[h].status

  def sock_send(h, ptr, len)
    s = @socks[h]
    data = mem.get_string(ptr, len)
    case s.kind
    when KIND_TCP
      n = s.io.write_nonblock(data, exception: false)
      if n == :wait_writable
        s.want_write = true
        return 0
      end
      s.want_write = true if n < len
      n
    when KIND_ICMP
      s.io.send(data, 0, Socket.sockaddr_in(0, s.dst))
      len
    else
      s.io.send(data, 0)
      len
    end
  rescue SystemCallError, IOError
    FAILED
  end

  def sock_recv(h, ptr, max)
    s = @socks[h]
    loop do
      data =
        if s.kind == KIND_TCP
          s.io.read_nonblock(max, exception: false)
        else
          s.io.recvfrom_nonblock(max, exception: false)
        end
      case data
      when :wait_readable
        s.want_read = true
        return 0
      when nil then return M32
      end
      if s.kind == KIND_ICMP
        data, from = data
        next unless from.ip_address == s.dst

        # macOS gives the IP header along with the ICMP message.
        data = data.byteslice((data.getbyte(0) & 0x0f) * 4..) if data.getbyte(0) >> 4 == 4
      elsif s.kind == KIND_UDP
        data = data.first
      end
      mem.set_string(data, ptr)
      return data.bytesize
    end
  rescue SystemCallError, IOError
    ERROR
  end

  def sock_shutdown(h)
    @socks[h].io.shutdown(:WR)
    nil
  rescue SystemCallError, IOError
    nil
  end

  def sock_close(h)
    @socks.delete(h)&.io&.close
    nil
  rescue SystemCallError, IOError
    nil
  end

  private

  def mem = @inst.memory.buffer
  def mono_ms = Process.clock_gettime(Process::CLOCK_MONOTONIC, :millisecond)

  def add(sock)
    @next_id += 1
    @socks[@next_id] = sock
    @next_id
  end

  def run
    delay = @inst.invoke("slirp_poll", mono_ms - @start)
    @deadline = delay == M64 ? nil : mono_ms + delay
    frames = []
    loop do
      n = @inst.invoke("slirp_output")
      break if n == M32

      frames << mem.get_string(@buf, n)
    end
    frames
  end

  def host_resolver
    line = File.foreach("/etc/resolv.conf").find { |l| l =~ /\Anameserver\s+\d+\.\d+\.\d+\.\d+/ }
    line ? line.split[1].split(".").map(&:to_i).pack("C4").unpack1("N") : 0x01010101
  rescue SystemCallError
    0x01010101
  end
end

# Runs the kw9p module as the guest's vsock peer; dewasm's WASI runtime does its file access.
# Every call answers at once, so the guest's own fiber calls the module directly.
class Share
  M32 = 0xffff_ffff

  # `dirs` is `[{ name:, path:, read_only: }]`.
  def initialize(dirs)
    preopens = dirs.to_h { |d| ["/#{d[:name]}", d[:path]] }
    env = { "KW9P_READONLY" => dirs.select { |d| d[:read_only] }.map { |d| d[:name] }.join(",") }
    @inst = Kw9p.new({}, args: ["kw9p"], env: env, preopens: preopens)
    @inst.invoke("_initialize")
    @buf = @inst.invoke("kw9p_buf")
  end

  # Takes the guest's address and the largest packet it receives, header included.
  def init(guest_cid, rx_max) = @inst.invoke("kw9p_init", guest_cid, rx_max)

  # Takes a packet from the guest: the 44-byte header, then the payload.
  def input(packet)
    mem.set_string(packet, @buf)
    @inst.invoke("kw9p_input", packet.bytesize)
  end

  # The length of the next packet for the guest, or 0.
  def pending = @inst.invoke("kw9p_pending")

  # The next packet for the guest, or `nil`.
  def recv
    n = @inst.invoke("kw9p_output")
    n == M32 ? nil : mem.get_string(@buf, n)
  end

  private

  def mem = @inst.memory.buffer
end
