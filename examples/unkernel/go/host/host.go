package host

// Host for the dewasm Go conversion of unkernel.wasm.
// It mirrors the JS host of unkernel 0.3.0 (`dist/_chunks/core.mjs`).
// Goroutines that pass control over channels stand in for JSPI stack switching.

import (
	"bytes"
	"crypto/rand"
	"encoding/binary"
	"fmt"
	"os"
	"regexp"
	"runtime/debug"
	"strings"
	"time"

	"unkernel-example/unkernel"
)

// Vsock is the host end of the guest's vsock device.
// Its calls answer at once: every packet for the guest is ready when Send returns.
type Vsock interface {
	Init(guestCID, rxMax uint32)
	Send(header, payload []byte)
	Pending() int
	Recv() []byte
}

// Network is the guest's network: frames it sends go to Send, frames for it come from Out.
type Network interface {
	Send(frame []byte)
	Out() <-chan []byte
	MAC() []byte
}

const (
	enodev       = 19
	eventClock   = 0
	eventFdRead  = 1
	eventFdWrite = 2
	errnoAgain   = 6
	errnoBadf    = 8
	errnoInval   = 28
	errnoNoent   = 44
	errnoNotdir  = 54
	errnoRofs    = 69
	irqConsole   = 2
	// Ctrl-] leaves the session, as in the JavaScript host and telnet.
	ctrlCloseBracket = 0x1d
	irqNet           = 4
	irqVsock         = 1 << 6
	vsockHeader      = 44
	subclockAbstime  = 1
)

func neg32(v uint32) uint32 { return -v }
func neg64(v uint64) uint64 { return -v }

type fdEntry struct {
	kind string
	data []byte
	pos  int
}

type died struct{ v any }

// Disk is a file attached as a `kwblk` block device.
type Disk struct {
	File     *os.File
	ReadOnly bool
}

type Host struct {
	p           *unkernel.Unkernel
	memory      *unkernel.Memory
	retFromFork func(uint64, uint64)
	args        [][]byte
	files       map[string][]byte
	disks       []Disk
	network     Network
	term        *terminal
	vsock       Vsock
	netRx       [][]byte
	fds         map[uint32]*fdEntry
	stderr      []byte
	start       time.Time
	input       chan []byte
	queued      []byte
	inOpen      bool
	script      []string
	tail        []byte
	typed       bool
	prompts     int
	parked      map[uint64]chan uint64
	current     chan uint64
	done        chan died
	Switches    int
	Idles       int
	Idle        time.Duration
}

func (h *Host) mem() []byte         { return h.memory.Bytes() }
func (h *Host) u32(a uint32) uint32 { return binary.LittleEndian.Uint32(h.mem()[a:]) }
func (h *Host) setU32(a, v uint32)  { binary.LittleEndian.PutUint32(h.mem()[a:], v) }
func (h *Host) u64(a uint32) uint64 { return binary.LittleEndian.Uint64(h.mem()[a:]) }
func (h *Host) setU64(a uint32, v uint64) {
	binary.LittleEndian.PutUint64(h.mem()[a:], v)
}

func (h *Host) irqAddr() uint32 { return uint32(h.p.Global("wasm_host_irqs")) }

func (h *Host) raiseIrq(bits uint32) { h.setU32(h.irqAddr(), h.u32(h.irqAddr())|bits) }

// pump moves arrived console input into the queue, waiting at most d.
func (h *Host) pump(d time.Duration) bool {
	if h.typed {
		h.typed = false
		h.raiseIrq(irqConsole)
		return true
	}
	// A `nil` channel never delivers, which switches its source off.
	var input <-chan []byte
	if h.inOpen {
		input = h.input
	}
	var resized <-chan struct{}
	if h.term != nil {
		resized = h.term.resized
	}
	var frames <-chan []byte
	if h.network != nil {
		frames = h.network.Out()
	}
	var timeout <-chan time.Time
	if d > 0 {
		t := time.NewTimer(d)
		defer t.Stop()
		timeout = t.C
	} else {
		closed := make(chan time.Time)
		close(closed)
		timeout = closed
	}
	select {
	case chunk, ok := <-input:
		if !ok {
			h.inOpen = false
			return false
		}
		h.queued = append(h.queued, chunk...)
		h.raiseIrq(irqConsole)
		return true
	case f := <-frames:
		h.netRx = append(h.netRx, f)
		// Take every frame already waiting, so one wake-up delivers a burst.
		for more := true; more; {
			select {
			case f := <-frames:
				h.netRx = append(h.netRx, f)
			default:
				more = false
			}
		}
		h.raiseIrq(irqNet)
		return true
	case <-resized:
		h.raiseIrq(irqConsole)
		return true
	case <-timeout:
		return false
	}
}

// `onOutput` types the next script line once the shell prints a prompt.
func (h *Host) onOutput(data []byte) {
	if len(h.script) == 0 {
		return
	}
	h.tail = append(h.tail, data...)
	if len(h.tail) > 64 {
		h.tail = h.tail[len(h.tail)-64:]
	}
	shown := ansiEscape.ReplaceAllString(string(h.tail), "")
	if !strings.HasSuffix(shown, "# ") && !strings.HasSuffix(shown, "$ ") && !strings.HasSuffix(shown, "\u21d2 ") {
		return
	}
	h.prompts++
	if h.prompts == 1 {
		fmt.Fprintf(os.Stderr, "[host] first prompt at %.2f s\n", time.Since(h.start).Seconds())
	}
	h.tail = nil
	h.queued = append(h.queued, h.script[0]...)
	h.script = h.script[1:]
	h.typed = true
}

func (h *Host) monoNs() uint64 { return uint64(time.Since(h.start).Nanoseconds()) }

func (h *Host) clockNs(id uint32) uint64 {
	if id == 0 {
		return uint64(time.Now().UnixNano())
	}
	return h.monoNs()
}

func (h *Host) iovecs(iovs, n uint32) [][2]uint32 {
	out := make([][2]uint32, n)
	for i := uint32(0); i < n; i++ {
		out[i] = [2]uint32{h.u32(iovs + 8*i), h.u32(iovs + 8*i + 4)}
	}
	return out
}

type sub struct {
	userdata uint64
	tag      uint8
	clock    uint32
	deadline uint64
	fd       uint32
}

type event struct {
	userdata uint64
	typ      uint8
	errno    uint16
	nbytes   uint64
}

func (h *Host) subscriptions(inp, n uint32) []sub {
	subs := make([]sub, n)
	for i := uint32(0); i < n; i++ {
		b := inp + 48*i
		s := sub{userdata: h.u64(b), tag: h.mem()[b+8]}
		if s.tag == eventClock {
			s.clock = h.u32(b + 16)
			timeout := h.u64(b + 24)
			if binary.LittleEndian.Uint16(h.mem()[b+40:])&subclockAbstime != 0 {
				s.deadline = timeout
			} else {
				s.deadline = h.clockNs(s.clock) + timeout
			}
		} else {
			s.fd = h.u32(b + 16)
		}
		subs[i] = s
	}
	return subs
}

func (h *Host) ready(subs []sub) []event {
	var evs []event
	for _, s := range subs {
		ev := event{userdata: s.userdata, typ: s.tag}
		if s.tag == eventClock {
			if h.clockNs(s.clock) >= s.deadline {
				evs = append(evs, ev)
			}
			continue
		}
		f := h.fds[s.fd]
		switch {
		case f == nil || f.kind == "dir":
			ev.errno = errnoBadf
		case s.tag == eventFdRead:
			switch f.kind {
			case "stdin":
				if len(h.queued) == 0 {
					continue
				}
				ev.nbytes = uint64(len(h.queued))
			case "file":
				ev.nbytes = uint64(len(f.data) - f.pos)
			default:
				ev.errno = errnoBadf
			}
		case s.tag != eventFdWrite || f.kind == "stdin":
			ev.errno = errnoBadf
		}
		evs = append(evs, ev)
	}
	return evs
}

func (h *Host) writeEvents(out, nevents uint32, evs []event) {
	for i, ev := range evs {
		b := out + 32*uint32(i)
		clear(h.mem()[b : b+32])
		h.setU64(b, ev.userdata)
		binary.LittleEndian.PutUint16(h.mem()[b+8:], ev.errno)
		h.mem()[b+10] = ev.typ
		h.setU64(b+16, ev.nbytes)
	}
	h.setU32(nevents, uint32(len(evs)))
}

var leadingSlash = regexp.MustCompile(`^(\.?/)+`)

var ansiEscape = regexp.MustCompile("\x1b\\[[0-9;?]*[A-Za-z]")

func (h *Host) wasi() map[string]any {
	return map[string]any{
		"args_sizes_get": func(argc, size uint32) uint32 {
			total := 0
			for _, a := range h.args {
				total += len(a)
			}
			h.setU32(argc, uint32(len(h.args)))
			h.setU32(size, uint32(total))
			return 0
		},
		"args_get": func(argv, out uint32) uint32 {
			for i, a := range h.args {
				h.setU32(argv+4*uint32(i), out)
				copy(h.mem()[out:], a)
				out += uint32(len(a))
			}
			return 0
		},
		"clock_time_get": func(id uint32, _ uint64, time uint32) uint32 {
			if id > 3 {
				return errnoInval
			}
			if id != 0 {
				h.pump(0)
			}
			h.setU64(time, h.clockNs(id))
			return 0
		},
		"random_get": func(ptr, n uint32) uint32 {
			rand.Read(h.mem()[ptr : ptr+n])
			return 0
		},
		"fd_write": func(fd, iovs, n, nwritten uint32) uint32 {
			f := h.fds[fd]
			if f == nil || (f.kind != "stdout" && f.kind != "stderr") {
				return errnoBadf
			}
			total := uint32(0)
			for _, v := range h.iovecs(iovs, n) {
				data := h.mem()[v[0] : v[0]+v[1]]
				if f.kind == "stdout" {
					os.Stdout.Write(data)
					h.onOutput(data)
				} else {
					h.stderr = append(h.stderr, data...)
					if len(h.stderr) > 4096 {
						h.stderr = h.stderr[len(h.stderr)-4096:]
					}
				}
				total += v[1]
			}
			h.setU32(nwritten, total)
			return 0
		},
		"fd_read": func(fd, iovs, n, nread uint32) uint32 {
			f := h.fds[fd]
			if f == nil {
				return errnoBadf
			}
			total := uint32(0)
			switch f.kind {
			case "stdin":
				for _, v := range h.iovecs(iovs, n) {
					got := copy(h.mem()[v[0]:v[0]+v[1]], h.queued)
					h.queued = h.queued[got:]
					total += uint32(got)
					if uint32(got) < v[1] {
						break
					}
				}
				if total == 0 && n > 0 {
					return errnoAgain
				}
			case "file":
				for _, v := range h.iovecs(iovs, n) {
					got := copy(h.mem()[v[0]:v[0]+v[1]], f.data[f.pos:])
					f.pos += got
					total += uint32(got)
					if uint32(got) < v[1] {
						break
					}
				}
			default:
				return errnoBadf
			}
			h.setU32(nread, total)
			return 0
		},
		"fd_close": func(fd uint32) uint32 {
			if f := h.fds[fd]; f == nil || f.kind != "file" {
				return errnoBadf
			}
			delete(h.fds, fd)
			return 0
		},
		"fd_filestat_get": func(fd, out uint32) uint32 {
			f := h.fds[fd]
			if f == nil {
				return errnoBadf
			}
			clear(h.mem()[out : out+64])
			typ := byte(2)
			switch f.kind {
			case "file":
				typ = 4
			case "dir":
				typ = 3
			}
			h.mem()[out+16] = typ
			h.setU64(out+24, 1)
			if f.kind == "file" {
				h.setU64(out+32, uint64(len(f.data)))
			}
			return 0
		},
		"fd_prestat_get": func(fd, out uint32) uint32 {
			if f := h.fds[fd]; f == nil || f.kind != "dir" {
				return errnoBadf
			}
			h.setU32(out, 0)
			h.setU32(out+4, 1)
			return 0
		},
		"path_open": func(dirfd, _, path, pathLen, oflags uint32, _, _ uint64, _, opened uint32) uint32 {
			d := h.fds[dirfd]
			if d == nil {
				return errnoBadf
			}
			if d.kind != "dir" {
				return errnoNotdir
			}
			if oflags&9 != 0 {
				return errnoRofs
			}
			name := leadingSlash.ReplaceAllString(string(h.mem()[path:path+pathLen]), "")
			data, ok := h.files[name]
			if !ok {
				return errnoNoent
			}
			if oflags&2 != 0 {
				return errnoNotdir
			}
			fd := uint32(4)
			for h.fds[fd] != nil {
				fd++
			}
			h.fds[fd] = &fdEntry{kind: "file", data: data}
			h.setU32(opened, fd)
			return 0
		},
		"poll_oneoff": func(inp, out, nsubs, nevents uint32) uint32 {
			if nsubs == 0 {
				return errnoInval
			}
			h.Idles++
			subs := h.subscriptions(inp, nsubs)
			for {
				if evs := h.ready(subs); len(evs) > 0 {
					h.writeEvents(out, nevents, evs)
					return 0
				}
				wait := 60 * time.Second
				for _, s := range subs {
					if s.tag == eventClock {
						now := h.clockNs(s.clock)
						d := time.Duration(0)
						if s.deadline > now {
							d = time.Duration(s.deadline - now)
						}
						wait = min(wait, d)
					}
				}
				sleptFrom := time.Now()
				got := h.pump(wait)
				h.Idle += time.Since(sleptFrom)
				if got {
					h.writeEvents(out, nevents, h.ready(subs))
					return 0
				}
			}
		},
		"sched_yield": func() uint32 {
			h.pump(0)
			return 0
		},
		"proc_exit": func(code uint32) {
			unkernel.Exit(int(code))
		},
	}
}

// `switchTo` runs each kernel task on its own goroutine; exactly one goroutine runs at a time.
// The value a resumed task receives is the task it was switched from.
func (h *Host) switchTo(prev, next uint64, isNew, prevDead uint32) uint64 {
	h.Switches++
	me := h.current
	if prevDead == 0 {
		h.parked[prev] = me
	}
	if isNew != 0 {
		delete(h.parked, next)
		ch := make(chan uint64, 1)
		h.current = ch
		go h.runTask(func() {
			h.retFromFork(prev, next)
			panic("task returned from ret_from_fork")
		})
	} else {
		target, ok := h.parked[next]
		if !ok {
			panic(fmt.Sprintf("switch to unknown task 0x%x", next))
		}
		delete(h.parked, next)
		h.current = target
		target <- prev
	}
	if prevDead != 0 {
		select {}
	}
	return <-me
}

func (h *Host) runTask(body func()) {
	defer func() {
		h.done <- died{recover()}
		select {}
	}()
	body()
}

const (
	blockOpRead  = 0
	blockOpWrite = 1
	blockOpFlush = 2
	blockFRo     = 1
	blockFFlush  = 2
)

func (h *Host) blockInfo(dev uint32, info uint64) uint32 {
	if int(dev) >= len(h.disks) {
		return neg32(enodev)
	}
	d := h.disks[dev]
	st, err := d.File.Stat()
	if err != nil {
		return neg32(5)
	}
	flags := uint32(blockFFlush)
	if d.ReadOnly {
		flags = blockFRo
	}
	h.setU64(uint32(info), uint64(st.Size()))
	h.setU32(uint32(info)+8, flags)
	h.setU32(uint32(info)+12, 512)
	return 0
}

// `blockSubmit` completes every request before returning, so no request is ever left pending.
func (h *Host) blockSubmit(req64 uint64) uint32 {
	req := uint32(req64)
	dev := h.u32(req)
	op := h.u32(req + 4)
	off := int64(h.u64(req+8)) * 512
	nseg := h.u32(req + 24)
	if int(dev) >= len(h.disks) {
		return neg32(enodev)
	}
	d := h.disks[dev]
	for i := uint32(0); i < nseg && (op == blockOpRead || op == blockOpWrite); i++ {
		a := h.u64(req + 32 + 16*i)
		l := h.u64(req + 40 + 16*i)
		seg := h.mem()[a : a+l]
		var err error
		if op == blockOpRead {
			_, err = d.File.ReadAt(seg, off)
		} else if d.ReadOnly {
			return neg32(30)
		} else {
			_, err = d.File.WriteAt(seg, off)
		}
		if err != nil {
			return neg32(5)
		}
		off += int64(l)
	}
	switch op {
	case blockOpRead, blockOpWrite:
	case blockOpFlush:
		if !d.ReadOnly {
			d.File.Sync()
		}
	default:
		return neg32(95)
	}
	return 0
}

func (h *Host) unkernel() map[string]any {
	return map[string]any{
		"wasm_switch_to":      h.switchTo,
		"wasm_snapshot_point": func(uint32, uint64, uint64, uint64) uint32 { return neg32(16) },
		"wasm_dump_stacktrace": func(out, max uint64) {
			s := debug.Stack()
			if uint64(len(s)) > max-1 {
				s = s[:max-1]
			}
			n := copy(h.mem()[out:], s)
			h.mem()[out+uint64(n)] = 0
		},
		"wasm_driver_console_size": func() uint32 {
			if h.term != nil {
				return h.term.size.Load()
			}
			return consoleSize(80, 24)
		},

		"wasm_driver_fb_init":   func() uint64 { return neg64(enodev) },
		"wasm_driver_fb_mode":   func() uint32 { return 1024<<16 | 768 },
		"wasm_driver_fb_attach": func(uint64, uint32, uint32, uint32, uint32) uint32 { return neg32(enodev) },

		"wasm_driver_virtio_init":         func(uint32) uint32 { return 0 },
		"wasm_driver_virtio_features":     func(uint32) uint64 { return 0 },
		"wasm_driver_virtio_set_features": func(uint32, uint64) uint32 { return neg32(enodev) },
		"wasm_driver_virtio_config":       func(uint32, uint32, uint64, uint32, uint32) {},
		"wasm_driver_virtio_status":       func(uint32, uint32) {},
		"wasm_driver_virtio_queue_max":    func(uint32, uint32) uint32 { return 0 },
		"wasm_driver_virtio_queue_set": func(uint32, uint32, uint32, uint64, uint64, uint64) uint32 {
			return neg32(enodev)
		},
		"wasm_driver_virtio_interrupt": func(uint32) uint32 { return 0 },
		"wasm_driver_virtio_notify":    func(uint32, uint32) {},

		"wasm_driver_serial_init":        func() uint32 { return neg32(enodev) },
		"wasm_driver_serial_set_signals": func(uint32, uint32) {},
		"wasm_driver_serial_status":      func(uint32) uint32 { return 0 },
		"wasm_driver_serial_read":        func(uint32, uint64, uint32) uint32 { return neg32(enodev) },
		"wasm_driver_serial_write":       func(uint32, uint64, uint32) uint32 { return neg32(enodev) },
		"wasm_driver_serial_open":        func(uint32) uint32 { return neg32(enodev) },
		"wasm_driver_serial_close":       func(uint32) {},
		"wasm_driver_serial_config":      func(uint32, uint32, uint32) {},

		"wasm_driver_block_info":   h.blockInfo,
		"wasm_driver_block_reap":   func() uint64 { return 0 },
		"wasm_driver_block_submit": h.blockSubmit,

		"wasm_driver_shm_init":    func(uint32) uint32 { return neg32(enodev) },
		"wasm_driver_shm_request": func(uint64, uint32) uint32 { return 0 },
		"wasm_driver_shm_reply":   func(uint32, uint32) {},
		"wasm_driver_shm_detach":  func(uint32) {},
		"wasm_driver_shm_attach":  func(uint32, uint32, uint32, uint64, uint64, uint32) {},

		"wasm_driver_net_init": func(mac uint64) uint64 {
			if h.network == nil {
				return neg64(1)
			}
			copy(h.mem()[mac:], h.network.MAC())
			return 0
		},
		"wasm_driver_net_rx_len": func() uint64 {
			if len(h.netRx) == 0 {
				h.pump(0)
			}
			if len(h.netRx) == 0 {
				return 0
			}
			return uint64(len(h.netRx[0]))
		},
		"wasm_driver_net_recv": func(buf, max uint64) uint64 {
			if len(h.netRx) == 0 {
				return 0
			}
			f := h.netRx[0]
			h.netRx = h.netRx[1:]
			if buf != 0 {
				copy(h.mem()[buf:buf+min(max, uint64(len(f)))], f)
			}
			return uint64(len(f))
		},
		"wasm_driver_net_send": func(buf, n uint64) uint64 {
			if h.network == nil {
				return neg64(enodev)
			}
			h.network.Send(append([]byte(nil), h.mem()[buf:buf+n]...))
			return n
		},

		"wasm_driver_usb_init":    func() uint32 { return neg32(enodev) },
		"wasm_driver_usb_port":    func(uint32) uint32 { return 0 },
		"wasm_driver_usb_cancel":  func(uint32) {},
		"wasm_driver_usb_port_op": func(uint32, uint32) uint32 { return neg32(enodev) },
		"wasm_driver_usb_reap":    func(uint64, uint32) uint32 { return 0 },
		"wasm_driver_usb_changed": func() uint32 { return 0 },
		"wasm_driver_usb_submit":  func(uint64) uint32 { return neg32(enodev) },

		"wasm_driver_input_init":  func() uint64 { return neg64(enodev) },
		"wasm_driver_input_read":  func(uint64, uint64) uint64 { return 0 },
		"wasm_driver_input_state": func(uint32) {},

		"wasm_driver_camera_init":   func() uint64 { return neg64(enodev) },
		"wasm_driver_camera_frame":  func(uint64, uint64, uint64, uint64) uint64 { return 0 },
		"wasm_driver_camera_stream": func(uint32, uint32, uint32, uint32, uint32, uint32, uint32) {},

		"wasm_driver_bt_init":   func() uint32 { return neg32(enodev) },
		"wasm_driver_bt_status": func() uint32 { return 0 },
		"wasm_driver_bt_info":   func(uint32) uint32 { return neg32(enodev) },
		"wasm_driver_bt_rx_len": func(uint32) uint32 { return 0 },
		"wasm_driver_bt_recv":   func(uint32, uint64, uint32) uint32 { return 0 },
		"wasm_driver_bt_open":   func(uint32) uint32 { return neg32(enodev) },
		"wasm_driver_bt_close":  func(uint32) {},
		"wasm_driver_bt_send":   func(uint32, uint64, uint32) uint32 { return neg32(enodev) },

		"wasm_driver_sound_init":          func() uint64 { return neg64(enodev) },
		"wasm_driver_sound_capture_event": func(uint32, uint32, uint32, uint32) {},
		"wasm_driver_sound_event":         func(uint32, uint32, uint32, uint32) {},
		"wasm_driver_sound_read":          func(uint64, uint64) uint64 { return 0 },
		"wasm_driver_sound_write":         func(uint64, uint64) uint64 { return 0 },

		"wasm_driver_vsock_init": func(guestCID, rxMax uint32) uint32 {
			if h.vsock == nil {
				return neg32(enodev)
			}
			h.vsock.Init(guestCID, rxMax)
			return 0
		},
		"wasm_driver_vsock_send": func(hdr, data uint64, n uint32) uint32 {
			mem := h.mem()
			h.vsock.Send(mem[hdr:hdr+vsockHeader], mem[data:data+uint64(n)])
			if h.vsock.Pending() > 0 {
				h.raiseIrq(irqVsock)
			}
			return 0
		},
		"wasm_driver_vsock_rx_len": func() uint32 {
			if h.vsock == nil {
				return 0
			}
			return uint32(h.vsock.Pending())
		},
		"wasm_driver_vsock_recv": func(buf uint64, max uint32) uint32 {
			pkt := h.vsock.Recv()
			if buf != 0 {
				copy(h.mem()[buf:buf+uint64(min(int(max), len(pkt)))], pkt)
			}
			return uint32(len(pkt))
		},
		// Only a snapshot keeps connections, and this host takes none.
		"wasm_driver_vsock_keep": func(uint32, uint32) uint32 { return 0 },

		"kw_host_jit_caps":    func() uint32 { return 0 },
		"kw_host_jit_free":    func(uint32) {},
		"kw_host_jit_compile": func(uint64, uint64, uint32, uint32) uint32 { return neg32(enodev) },
	}
}

// Boot instantiates the kernel and runs it until `proc_exit`, returning the exit code.
func (h *Host) readStdin() {
	buf := make([]byte, 65536)
	for {
		n, err := os.Stdin.Read(buf)
		if h.term != nil && bytes.IndexByte(buf[:n], ctrlCloseBracket) >= 0 {
			h.term.restore()
			fmt.Fprintf(os.Stderr, "\r\n[host] Ctrl-] pressed, exiting\n")
			os.Exit(0)
		}
		if n > 0 {
			h.input <- append([]byte(nil), buf[:n]...)
		}
		if err != nil {
			close(h.input)
			return
		}
	}
}

// A non-empty script replaces standard input: its lines are typed one per shell prompt.
// A `network` other than `nil` takes the guest's network device.
func Boot(cmdline string, initrd []byte, memoryMiB uint32, script string, disks []Disk, network Network, vsock Vsock) int {
	h := &Host{
		vsock:   vsock,
		network: network,
		disks:   disks,
		args:    [][]byte{[]byte("vmlinux\x00"), []byte(cmdline + "\x00")},
		files:   map[string][]byte{"initrd": initrd},
		fds:     map[uint32]*fdEntry{0: {kind: "stdin"}, 1: {kind: "stdout"}, 2: {kind: "stderr"}, 3: {kind: "dir"}},
		start:   time.Now(),
		input:   make(chan []byte, 64),
		inOpen:  true,
		parked:  map[uint64]chan uint64{},
		done:    make(chan died, 1),
	}
	if script != "" {
		h.script = strings.SplitAfter(script, "\n")
		h.inOpen = false
	} else {
		h.term = openTerminal()
		go h.readStdin()
	}
	pages := memoryMiB * 16
	t0 := time.Now()
	h.current = make(chan uint64, 1)
	go h.runTask(func() {
		h.memory = unkernel.NewMemory(pages, pages)
		h.p = unkernel.NewUnkernel(unkernel.Imports{
			"env":                    map[string]any{"memory": h.memory},
			"unkernel":               h.unkernel(),
			"wasi_snapshot_preview1": h.wasi(),
		}, nil, nil, nil)
		h.retFromFork = h.p.Exports["ret_from_fork"].(func(uint64, uint64))
		fmt.Fprintf(os.Stderr, "[host] instantiated in %.2f s\n", time.Since(t0).Seconds())
		h.p.Exports["_start"].(func())()
		panic("_start returned")
	})
	d := <-h.done
	h.term.restore()
	code := 1
	if c, ok := unkernel.ExitCode(d.v); ok {
		code = c
		reason := "halt"
		if code == 253 {
			reason = "panic: " + string(h.stderr)
		}
		fmt.Fprintf(os.Stderr, "\r\n[host] proc_exit(%d) %s\n", code, reason)
	} else {
		fmt.Fprintf(os.Stderr, "\r\n[host] died: %v\n", d.v)
	}
	fmt.Fprintf(os.Stderr, "[host] %.2f s, switches %d, idles %d, idle %.2f s\n", time.Since(t0).Seconds(), h.Switches, h.Idles, h.Idle.Seconds())
	return code
}
