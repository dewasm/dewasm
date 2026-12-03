func RunTest() {
	inst := NewLibpcap(nil, nil, nil, nil)
	inst.Exports["_initialize"].(func())()
	mem := inst.memory
	malloc := inst.Exports["malloc"].(func(uint32) uint32)
	cstr := func(s string) uint32 {
		b := append([]byte(s), 0)
		p := malloc(uint32(len(b)))
		mem.init(uint64(p), b, 0, uint64(len(b)))
		return p
	}

	compile := inst.Exports["compile_filter"].(func(uint32, uint32, uint32) uint32)
	prog := compile(cstr(os.Args[1]), 1, 65535)
	if prog == 0 {
		panic("compile failed")
	}
	n := mem.i32_load(uint64(prog))
	for i := uint32(0); i < n; i++ {
		base := prog + 4 + i*8
		code := uint32(mem.data[base]) | uint32(mem.data[base+1])<<8
		jt := uint32(mem.data[base+2])
		jf := uint32(mem.data[base+3])
		k := mem.i32_load(uint64(base + 4))
		fmt.Printf("%d %d %d %d\n", code, jt, jf, k)
	}
	inst.Exports["free"].(func(uint32))(prog)
}
