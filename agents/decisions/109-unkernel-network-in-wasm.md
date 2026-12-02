# Decision 109: unkernel Example Runs Its Network and File Sharing as Converted Wasm Modules

Status: **Accepted, 2026-12-02.**
[`examples/unkernel/`](../../examples/unkernel/) boots the `unkernel` 0.3.0 Linux kernel from its `npm` package.
It has hosts in Go, Java, Ruby, and Python.
Each host gives the guest a network and shared host directories.
Both come from two Rust crates in the example, built to wasm and converted by dewasm.
The example is not in CI.

## Context

`unkernel.wasm` is Linux as one wasm module.
Its imports are a small device surface: a console, block devices, a network device, and vsock.
The JavaScript host of the package implements them; this example ports that host to four languages.

The network device sends and takes Ethernet frames.
A guest that opens a TCP connection needs a TCP/IP stack on the host side, as QEMU's slirp is.
The guest mounts a host directory with `kwbox 9p` over vsock, so file sharing needs a 9P2000.L server.
Both are protocol code with timers, retransmission, and state per connection.

## Decision

Protocol code that every host would need is written once, as a wasm module that dewasm converts.
A host implements only what the module imports, and those imports are plain operating system calls.

- [`slirp/`](../../examples/unkernel/slirp/) is the network.
  It runs `smoltcp` on `wasm32-unknown-unknown`, and handles DHCP, UDP, and ICMP echo by hand.
  It imports eight socket calls: open, status, send, receive, shut down, close, listen, accept.
- [`kw9p/`](../../examples/unkernel/kw9p/) is the 9p server, on `wasm32-wasip1`.
  Its files are WASI preopens, so a host needs no file code beyond dewasm's WASI runtime.

The criterion: *when each host language would carry its own copy of a protocol, convert one copy.*
The example then shows dewasm twice: once on the kernel, and once on code the example owns.

## Rejected alternatives

- **A native stack in each host.**
  Go has `gvisor.dev/gvisor/pkg/tcpip`, and a survey host used it.
  Java, Ruby, and Python have no TCP/IP stack in user space to take.
  Four stacks would behave in four ways, and each would need its own fixes.
- **An external process, such as `passt` or `libslirp`.**
  It adds a native dependency that macOS hosts lack, and it is not portable to every host language.
- **Network only, and file sharing through a disk image.**
  A disk image cannot be shared with the host while the guest runs.

## Consequences

- A fix to the network or to 9p lands once and reaches every host.
- Each host's code for the two modules is 260 to 520 lines: the socket loop and the module calls.
  The two crates are 1,900 lines of Rust, with `smoltcp` under them.
- The two modules are converted on every build, so the example also tests dewasm on new Rust code.
- On arm64, Go 1.27 and older compile some builds of the `slirp` module wrongly (`golang/go#83578`).
  The crate's release profile keeps the one build that runs, with `lto = false`.
  Revisit it once a fixed Go is released.
- The example is outside CI and outside the `cargo test` speed categories.
  A boot to the first prompt takes over 20 seconds in Ruby or Python.
