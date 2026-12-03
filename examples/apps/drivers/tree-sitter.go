func RunTest() {
	inst := NewTreesitter(nil, nil, nil, nil)
	inst.Exports["_initialize"].(func())()
	mem := inst.memory
	malloc := inst.Exports["malloc"].(func(uint32) uint32)
	cstr := func(s string) uint32 {
		b := append([]byte(s), 0)
		p := malloc(uint32(len(b)))
		mem.init(uint64(p), b, 0, uint64(len(b)))
		return p
	}

	src := os.Args[1]
	parse := inst.Exports["parse_source"].(func(uint32, uint32) uint32)
	r := parse(cstr(src), uint32(len(src)))
	if r == 0 {
		panic("parse failed")
	}
	end := r
	for mem.data[end] != 0 {
		end++
	}
	fmt.Println(string(mem.read_string(uint64(r), uint64(end-r))))
	inst.Exports["free"].(func(uint32))(r)
}
