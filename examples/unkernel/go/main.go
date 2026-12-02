// Boots unkernel.wasm converted to Go by dewasm.
//
// usage: unkernel BOOT_DIR [MEMORY_MIB]
//
// BOOT_DIR holds unkernel.initrd and unkernel.cmdline.
// `UNKERNEL_DISKS=path[:ro],...` attaches files as disks.
// `UNKERNEL_NET=1` attaches the network, and `UNKERNEL_FORWARD=8080:80,...` forwards host ports.
// `UNKERNEL_SHARE=name=dir[:ro],...` serves directories that `kwbox 9p name dir` mounts.
// `UNKERNEL_INPUT` types its lines at the shell's prompts in place of standard input.
package main

import (
	"fmt"
	"os"
	"path/filepath"
	"strconv"
	"strings"

	"unkernel-example/host"
	"unkernel-example/share"
	"unkernel-example/slirpnet"
)

func main() {
	if len(os.Args) < 2 {
		fmt.Fprintln(os.Stderr, "usage: unkernel BOOT_DIR [MEMORY_MIB]")
		os.Exit(2)
	}
	dir := os.Args[1]
	mib := uint64(128)
	if len(os.Args) > 2 {
		mib, _ = strconv.ParseUint(os.Args[2], 10, 32)
	}
	read := func(name string) []byte {
		b, err := os.ReadFile(filepath.Join(dir, name))
		if err != nil {
			panic(err)
		}
		return b
	}
	cmdline := os.Getenv("UNKERNEL_CMDLINE")
	if cmdline == "" {
		cmdline = string(read("unkernel.cmdline"))
	}
	script := strings.ReplaceAll(os.Getenv("UNKERNEL_INPUT"), `\n`, "\n")
	var disks []host.Disk
	for _, spec := range strings.Split(os.Getenv("UNKERNEL_DISKS"), ",") {
		if spec == "" {
			continue
		}
		path, readOnly := strings.CutSuffix(spec, ":ro")
		flag := os.O_RDWR
		if readOnly {
			flag = os.O_RDONLY
		}
		f, err := os.OpenFile(path, flag, 0)
		if err != nil {
			panic(err)
		}
		disks = append(disks, host.Disk{File: f, ReadOnly: readOnly})
	}
	var network host.Network
	if os.Getenv("UNKERNEL_NET") != "" {
		var forwards []slirpnet.Forward
		for _, spec := range strings.Split(os.Getenv("UNKERNEL_FORWARD"), ",") {
			var f slirpnet.Forward
			if _, err := fmt.Sscanf(spec, "%d:%d", &f.HostPort, &f.GuestPort); err == nil {
				forwards = append(forwards, f)
			}
		}
		n, err := slirpnet.New(forwards)
		if err != nil {
			panic(err)
		}
		n.Log = func(format string, args ...any) { fmt.Fprintf(os.Stderr, "[host] "+format+"\n", args...) }
		network = n
	}
	var vsock host.Vsock
	var dirs []share.Dir
	for _, spec := range strings.Split(os.Getenv("UNKERNEL_SHARE"), ",") {
		name, path, ok := strings.Cut(spec, "=")
		if !ok {
			continue
		}
		path, readOnly := strings.CutSuffix(path, ":ro")
		dirs = append(dirs, share.Dir{Name: name, Path: path, ReadOnly: readOnly})
	}
	if len(dirs) > 0 {
		vsock = share.New(dirs)
	}
	os.Exit(host.Boot(cmdline, read("unkernel.initrd"), uint32(mib), script, disks, network, vsock))
}
