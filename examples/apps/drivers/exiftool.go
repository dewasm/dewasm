func RunTest() {
	inst := NewZeroperl(
		Imports{"env": map[string]any{"call_host_function": func(a, b, c uint32) uint32 { return 0 }}},
		nil, nil, map[string]string{
			"/dev/null": "/dev/null",
			"/work":     os.Args[1],
			"/img":      os.Args[2],
		})
	inst.Exports["_initialize"].(func())()
	if rc := inst.Exports["zeroperl_init"].(func() uint32)(); rc != 0 {
		panic(fmt.Sprintf("zeroperl_init rc=%d", rc))
	}
	mem := inst.memory

	quote := strings.NewReplacer(`\`, `\\`, `'`, `\'`)
	var exiftoolArgs []string
	for _, a := range os.Args[3:] {
		exiftoolArgs = append(exiftoolArgs, "'"+quote.Replace(a)+"'")
	}
	driver := append([]byte(`BEGIN { *CORE::GLOBAL::exit = sub (;$) { die "zeroperl_exit\n" }; }
@ARGV = (`+strings.Join(exiftoolArgs, ", ")+`);
$0 = '/work/exiftool';
do '/work/exiftool';
`), 0)
	ptr := inst.Exports["malloc"].(func(uint32) uint32)(uint32(len(driver)))
	mem.init(uint64(ptr), driver, 0, uint64(len(driver)))
	inst.Exports["zeroperl_eval"].(func(uint32, uint32, uint32, uint32) uint32)(ptr, 0, 0, 0)
	inst.Exports["zeroperl_flush"].(func() uint32)()
}
