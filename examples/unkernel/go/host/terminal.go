package host

import (
	"fmt"
	"os"
	"os/signal"
	"sync/atomic"
	"syscall"

	"golang.org/x/term"
)

// The console size as the guest reads it: rows in the high half, columns in the low half.
func consoleSize(cols, rows int) uint32 {
	return uint32(min(rows, 0xffff))<<16 | uint32(min(cols, 0xffff))
}

// terminal holds standard input in raw mode, so the guest's line discipline does the editing.
type terminal struct {
	fd      int
	saved   *term.State
	size    atomic.Uint32
	resized chan struct{}
}

// `openTerminal` returns `nil` when standard input is not a terminal.
func openTerminal() *terminal {
	fd := int(os.Stdin.Fd())
	if !term.IsTerminal(fd) {
		return nil
	}
	saved, err := term.MakeRaw(fd)
	if err != nil {
		return nil
	}
	t := &terminal{fd: fd, saved: saved, resized: make(chan struct{}, 1)}
	t.measure()
	// A signal that ends the host first gives the terminal its settings back.
	stop := make(chan os.Signal, 1)
	signal.Notify(stop, syscall.SIGTERM, syscall.SIGHUP, syscall.SIGINT)
	go func() {
		sig := (<-stop).(syscall.Signal)
		t.restore()
		fmt.Fprintf(os.Stderr, "\r\n[host] %v, exiting\n", sig)
		os.Exit(128 + int(sig))
	}()
	winch := make(chan os.Signal, 1)
	signal.Notify(winch, syscall.SIGWINCH)
	go func() {
		for range winch {
			if t.measure() {
				select {
				case t.resized <- struct{}{}:
				default:
				}
			}
		}
	}()
	return t
}

// measure reads the window size and reports whether it changed.
func (t *terminal) measure() bool {
	cols, rows, err := term.GetSize(t.fd)
	if err != nil || cols == 0 || rows == 0 {
		return false
	}
	size := consoleSize(cols, rows)
	return t.size.Swap(size) != size
}

func (t *terminal) restore() {
	if t != nil {
		term.Restore(t.fd, t.saved)
	}
}
