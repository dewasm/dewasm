package unkernel

// What a host in another package needs from the generated code.
// Keep this file small and stable: a change to it recompiles the whole generated package.

// `NewMemory` makes a linear memory of `min` pages that may grow to `max`.
func NewMemory(min, max uint32) *Memory { return newMemory(min, max) }

// Bytes is the memory's current storage; it is replaced when the memory grows.
func (m *Memory) Bytes() []byte { return m.data }

// Global reads an exported integer global.
func (p *Unkernel) Global(name string) uint64 {
	switch g := p.Exports[name].(type) {
	case *global[uint64]:
		return g.value
	case *global[uint32]:
		return uint64(g.value)
	}
	panic("no integer global " + name)
}

// Exit ends the run the way `proc_exit` does.
func Exit(code int) { Rt.exit(code) }

// `ExitCode` reports whether a recovered panic value is an exit, and its code.
func ExitCode(v any) (int, bool) {
	e, ok := v.(*rtExit)
	if !ok {
		return 0, false
	}
	return e.code, true
}
