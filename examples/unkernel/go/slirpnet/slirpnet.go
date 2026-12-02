// Package `slirpnet` runs the slirp module, converted from wasm by dewasm, as the guest's network.
// The module holds the TCP/IP stack; this package only gives it non-blocking host sockets.
// One goroutine owns the module and calls it for guest frames, socket events, and its timer.
package slirpnet

import (
	"bufio"
	"encoding/binary"
	"fmt"
	"io"
	"math/rand/v2"
	"net"
	"os"
	"strings"
	"sync"
	"time"

	"golang.org/x/net/icmp"

	"unkernel-example/slirp"
)

// `GuestMAC` is the address the guest's network device reports.
var GuestMAC = []byte{0x52, 0x54, 0x00, 0x12, 0x34, 0x56}

const (
	// `maxBuffered` bounds the bytes a socket holds in either direction before it pushes back.
	maxBuffered  = 1 << 20
	maxDatagrams = 256
)

// Net carries frames between the guest and the slirp module.
type Net struct {
	p     *slirp.Slirp
	mem   *slirp.Memory
	buf   uint32
	input func(uint32)
	poll  func(uint64) uint64
	out   func() uint32
	start time.Time

	in     chan []byte
	frames chan []byte
	wake   chan struct{}
	socks  map[uint32]*sock
	nextID uint32
	Log    func(format string, args ...any)
}

// Forward makes the host's loopback port HostPort reach the guest's TCP port GuestPort.
type Forward struct{ HostPort, GuestPort int }

func New(forwards []Forward) (*Net, error) {
	n := &Net{
		start:  time.Now(),
		in:     make(chan []byte, 4096),
		frames: make(chan []byte, 4096),
		wake:   make(chan struct{}, 1),
		socks:  map[uint32]*sock{},
		Log:    func(string, ...any) {},
	}
	n.p = slirp.NewSlirp(slirp.Imports{"slirp_host": n.imports()}, nil, nil, nil)
	n.mem = n.p.Exports["memory"].(*slirp.Memory)
	n.buf = n.p.Exports["slirp_buf"].(func() uint32)()
	n.input = n.p.Exports["slirp_input"].(func(uint32))
	n.poll = n.p.Exports["slirp_poll"].(func(uint64) uint64)
	n.out = n.p.Exports["slirp_output"].(func() uint32)
	n.p.Exports["slirp_init"].(func(uint32, uint64, uint64))(hostResolver(), rand.Uint64(), 0)
	forward := n.p.Exports["slirp_forward"].(func(uint32, uint32) uint32)
	for _, f := range forwards {
		if int32(forward(uint32(f.HostPort), uint32(f.GuestPort))) < 0 {
			return nil, fmt.Errorf("slirp: cannot listen on 127.0.0.1:%d", f.HostPort)
		}
	}
	go n.run()
	return n, nil
}

func (n *Net) MAC() []byte        { return GuestMAC }
func (n *Net) Out() <-chan []byte { return n.frames }
func (n *Net) Send(frame []byte)  { n.in <- frame }

func (n *Net) signal() {
	select {
	case n.wake <- struct{}{}:
	default:
	}
}

func (n *Net) run() {
	timer := time.NewTimer(time.Hour)
	for {
		select {
		case f := <-n.in:
			n.feed(f)
			for more := true; more; {
				select {
				case f := <-n.in:
					n.feed(f)
				default:
					more = false
				}
			}
		case <-n.wake:
		case <-timer.C:
		}
		delay := int64(n.poll(uint64(time.Since(n.start).Milliseconds())))
		for {
			k := int32(n.out())
			if k < 0 {
				break
			}
			n.frames <- append([]byte(nil), n.mem.Bytes()[n.buf:n.buf+uint32(k)]...)
		}
		if delay < 0 {
			delay = int64(time.Hour / time.Millisecond)
		}
		timer.Reset(time.Duration(delay) * time.Millisecond)
	}
}

func (n *Net) feed(f []byte) {
	copy(n.mem.Bytes()[n.buf:], f)
	n.input(uint32(len(f)))
}

// `sock` is a host socket behind one guest connection or UDP flow.
// Its goroutines move bytes between the connection and the buffers.
// The module reads and writes only the buffers.
type sock struct {
	udp  bool
	mu   sync.Mutex
	cond *sync.Cond
	conn io.ReadWriteCloser
	// A listening socket keeps its connections here until the module takes them.
	ln       net.Listener
	accepted []net.Conn
	// 0 while connecting, 1 connected, -1 failed.
	status int32
	rbuf   []byte
	rq     [][]byte
	eof    bool
	failed bool
	wbuf   []byte
	// `inflight` counts the bytes the writer took from `wbuf` and has not written yet.
	inflight int
	shut     bool
	closed   bool
}

func neg(v int32) uint32 { return uint32(v) }

// The kinds of socket that `sock_open` takes.
const (
	kindTCP  = 0
	kindUDP  = 1
	kindICMP = 2
)

func (n *Net) add(s *sock) uint32 {
	n.nextID++
	n.socks[n.nextID] = s
	return n.nextID
}

// `pingConn` is an unprivileged ICMP socket used for echo to one address.
// The system may replace the echo identifier; the module puts the guest's back.
type pingConn struct {
	c   *icmp.PacketConn
	dst net.Addr
}

func (p *pingConn) Write(b []byte) (int, error) { return p.c.WriteTo(b, p.dst) }
func (p *pingConn) Close() error                { return p.c.Close() }

func (p *pingConn) Read(b []byte) (int, error) {
	for {
		k, from, err := p.c.ReadFrom(b)
		if err != nil || from.(*net.UDPAddr).IP.Equal(p.dst.(*net.UDPAddr).IP) {
			return k, err
		}
	}
}

func (s *sock) acceptLoop(n *Net) {
	for {
		c, err := s.ln.Accept()
		if err != nil {
			return
		}
		c.(*net.TCPConn).SetNoDelay(true)
		s.mu.Lock()
		s.accepted = append(s.accepted, c)
		s.mu.Unlock()
		n.signal()
	}
}

func (n *Net) imports() map[string]any {
	mem := func(ptr, size uint32) []byte { return n.mem.Bytes()[ptr : ptr+size] }
	return map[string]any{
		"sock_open": func(kind, ip, port uint32) uint32 {
			s := &sock{udp: kind != kindTCP}
			s.cond = sync.NewCond(&s.mu)
			dst := net.IP(binary.BigEndian.AppendUint32(nil, ip))
			addr := net.JoinHostPort(dst.String(), fmt.Sprint(port))
			switch kind {
			case kindICMP:
				c, err := icmp.ListenPacket("udp4", "0.0.0.0")
				if err != nil {
					n.Log("slirp: ping %s: %v", dst, err)
					return neg(-1)
				}
				s.conn, s.status = &pingConn{c, &net.UDPAddr{IP: dst}}, 1
				go s.readDatagrams(n)
			case kindUDP:
				c, err := net.Dial("udp", addr)
				if err != nil {
					n.Log("slirp: udp %s: %v", addr, err)
					return neg(-1)
				}
				s.conn, s.status = c, 1
				go s.readDatagrams(n)
			default:
				go s.dial(n, addr)
			}
			return n.add(s)
		},
		"sock_listen": func(port uint32) uint32 {
			ln, err := net.Listen("tcp", net.JoinHostPort("127.0.0.1", fmt.Sprint(port)))
			if err != nil {
				return neg(-1)
			}
			s := &sock{ln: ln, status: 1}
			s.cond = sync.NewCond(&s.mu)
			go s.acceptLoop(n)
			return n.add(s)
		},
		"sock_accept": func(h uint32) uint32 {
			s := n.socks[h]
			s.mu.Lock()
			if len(s.accepted) == 0 {
				s.mu.Unlock()
				return neg(-1)
			}
			c := s.accepted[0]
			s.accepted = s.accepted[1:]
			s.mu.Unlock()
			t := &sock{conn: c, status: 1}
			t.cond = sync.NewCond(&t.mu)
			go t.readStream(n)
			go t.writeStream(n)
			return n.add(t)
		},
		"sock_status": func(h uint32) uint32 {
			s := n.socks[h]
			s.mu.Lock()
			defer s.mu.Unlock()
			return uint32(s.status)
		},
		"sock_send": func(h, ptr, size uint32) uint32 {
			s := n.socks[h]
			data := mem(ptr, size)
			if s.udp {
				if _, err := s.conn.Write(data); err != nil {
					return neg(-1)
				}
				return size
			}
			s.mu.Lock()
			defer s.mu.Unlock()
			if s.failed {
				return neg(-1)
			}
			k := min(len(data), maxBuffered-len(s.wbuf)-s.inflight)
			s.wbuf = append(s.wbuf, data[:k]...)
			s.cond.Broadcast()
			return uint32(k)
		},
		"sock_recv": func(h, ptr, size uint32) uint32 {
			s := n.socks[h]
			s.mu.Lock()
			defer s.mu.Unlock()
			if s.udp {
				if len(s.rq) == 0 {
					return 0
				}
				d := s.rq[0]
				s.rq = s.rq[1:]
				return uint32(copy(mem(ptr, size), d))
			}
			switch {
			case len(s.rbuf) > 0:
				k := copy(mem(ptr, size), s.rbuf)
				s.rbuf = s.rbuf[k:]
				s.cond.Broadcast()
				return uint32(k)
			case s.failed:
				return neg(-2)
			case s.eof:
				return neg(-1)
			}
			return 0
		},
		"sock_shutdown": func(h uint32) {
			s := n.socks[h]
			s.mu.Lock()
			s.shut = true
			s.cond.Broadcast()
			s.mu.Unlock()
		},
		"sock_close": func(h uint32) {
			s := n.socks[h]
			delete(n.socks, h)
			s.mu.Lock()
			s.closed = true
			s.cond.Broadcast()
			c, ln := s.conn, s.ln
			s.mu.Unlock()
			if c != nil {
				c.Close()
			}
			if ln != nil {
				ln.Close()
			}
		},
	}
}

func (s *sock) dial(n *Net, addr string) {
	c, err := net.DialTimeout("tcp", addr, 20*time.Second)
	s.mu.Lock()
	switch {
	case err != nil:
		n.Log("slirp: tcp %s: %v", addr, err)
		s.status = -1
	case s.closed:
		c.Close()
	default:
		s.conn, s.status = c, 1
		go s.readStream(n)
		go s.writeStream(n)
	}
	s.mu.Unlock()
	n.signal()
}

func (s *sock) readStream(n *Net) {
	buf := make([]byte, 64*1024)
	for {
		s.mu.Lock()
		for len(s.rbuf) >= maxBuffered && !s.closed {
			s.cond.Wait()
		}
		closed := s.closed
		s.mu.Unlock()
		if closed {
			return
		}
		k, err := s.conn.Read(buf)
		s.mu.Lock()
		s.rbuf = append(s.rbuf, buf[:k]...)
		if err == io.EOF {
			s.eof = true
		} else if err != nil {
			s.failed = !s.closed
		}
		s.mu.Unlock()
		n.signal()
		if err != nil {
			return
		}
	}
}

func (s *sock) writeStream(n *Net) {
	for {
		s.mu.Lock()
		for len(s.wbuf) == 0 && !s.shut && !s.closed {
			s.cond.Wait()
		}
		if s.closed {
			s.mu.Unlock()
			return
		}
		if len(s.wbuf) == 0 {
			s.mu.Unlock()
			s.conn.(*net.TCPConn).CloseWrite()
			return
		}
		chunk := s.wbuf
		s.wbuf = nil
		s.inflight = len(chunk)
		s.mu.Unlock()
		_, err := s.conn.Write(chunk)
		s.mu.Lock()
		s.inflight = 0
		if err != nil {
			s.failed = !s.closed
		}
		s.mu.Unlock()
		n.signal()
		if err != nil {
			return
		}
	}
}

func (s *sock) readDatagrams(n *Net) {
	buf := make([]byte, 65536)
	for {
		k, err := s.conn.Read(buf)
		if err != nil {
			return
		}
		s.mu.Lock()
		if len(s.rq) < maxDatagrams {
			s.rq = append(s.rq, append([]byte(nil), buf[:k]...))
		}
		s.mu.Unlock()
		n.signal()
	}
}

// `hostResolver` is the first IPv4 name server of the host, or a public one.
func hostResolver() uint32 {
	if f, err := os.Open("/etc/resolv.conf"); err == nil {
		defer f.Close()
		sc := bufio.NewScanner(f)
		for sc.Scan() {
			fields := strings.Fields(sc.Text())
			if len(fields) >= 2 && fields[0] == "nameserver" {
				if ip := net.ParseIP(fields[1]).To4(); ip != nil {
					return binary.BigEndian.Uint32(ip)
				}
			}
		}
	}
	return 0x01010101
}
