package slirp

// Bytes is the memory's current storage; it is replaced when the memory grows.
func (m *Memory) Bytes() []byte { return m.data }
