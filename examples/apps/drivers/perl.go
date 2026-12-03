func RunTest() {
	inst := NewZeroperl(
		Imports{"env": map[string]any{"call_host_function": func(a, b, c uint32) uint32 { return 0 }}},
		nil, nil, map[string]string{"/dev/null": "/dev/null"})
	inst.Exports["_initialize"].(func())()
	if rc := inst.Exports["zeroperl_init"].(func() uint32)(); rc != 0 {
		panic(fmt.Sprintf("zeroperl_init rc=%d", rc))
	}
	mem := inst.memory

	prog := append([]byte(os.Args[1]), 0)
	ptr := inst.Exports["malloc"].(func(uint32) uint32)(uint32(len(prog)))
	mem.init(uint64(ptr), prog, 0, uint64(len(prog)))
	inst.Exports["zeroperl_eval"].(func(uint32, uint32, uint32, uint32) uint32)(ptr, 0, 0, 0)
	inst.Exports["zeroperl_flush"].(func() uint32)()
}
