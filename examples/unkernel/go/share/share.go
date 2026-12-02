// Package share runs the kw9p module, converted from wasm by dewasm, as the guest's vsock peer.
// The module serves host directories over 9p; dewasm's WASI runtime does its file access.
// Every call answers at once, so the guest's own thread calls the module directly.
package share

import (
	"strings"

	"unkernel-example/kw9p"
)

// `Dir` is a host directory the guest mounts with `kwbox 9p NAME MOUNTPOINT`.
type Dir struct {
	Name, Path string
	ReadOnly   bool
}

type Server struct {
	mem     *kw9p.Memory
	buf     uint32
	init    func(uint32, uint32)
	input   func(uint32)
	pending func() uint32
	output  func() uint32
}

func New(dirs []Dir) *Server {
	preopens := map[string]string{}
	var readOnly []string
	for _, d := range dirs {
		preopens["/"+d.Name] = d.Path
		if d.ReadOnly {
			readOnly = append(readOnly, d.Name)
		}
	}
	env := []string{"KW9P_READONLY=" + strings.Join(readOnly, ",")}
	p := kw9p.NewKw9p(kw9p.Imports{}, []string{"kw9p"}, env, preopens)
	if initialize, ok := p.Exports["_initialize"].(func()); ok {
		initialize()
	}
	return &Server{
		mem:     p.Exports["memory"].(*kw9p.Memory),
		buf:     p.Exports["kw9p_buf"].(func() uint32)(),
		init:    p.Exports["kw9p_init"].(func(uint32, uint32)),
		input:   p.Exports["kw9p_input"].(func(uint32)),
		pending: p.Exports["kw9p_pending"].(func() uint32),
		output:  p.Exports["kw9p_output"].(func() uint32),
	}
}

// `Init` takes the guest's address and the largest packet it receives, header included.
func (s *Server) Init(guestCID, rxMax uint32) { s.init(guestCID, rxMax) }

// Send takes a packet from the guest: the 44-byte header, then the payload.
func (s *Server) Send(header, payload []byte) {
	b := s.mem.Bytes()[s.buf:]
	copy(b, header)
	copy(b[len(header):], payload)
	s.input(uint32(len(header) + len(payload)))
}

// Pending is the length of the next packet for the guest, or 0.
func (s *Server) Pending() int { return int(s.pending()) }

// `Recv` returns the next packet for the guest, or `nil`.
func (s *Server) Recv() []byte {
	k := int32(s.output())
	if k < 0 {
		return nil
	}
	return s.mem.Bytes()[s.buf : s.buf+uint32(k)]
}
