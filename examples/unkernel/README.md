# unkernel on dewasm

[unkernel](https://github.com/pithings/unkernel) is Linux as one wasm module.
dewasm converts it to Go, Java, Ruby, and Python, and each host boots it to a shell.
The network ([`slirp/`](slirp/)) and file sharing ([`kw9p/`](kw9p/)) are wasm modules converted the same way.

```sh
examples/unkernel/go/run.sh
```

Swap `go` for `java`, `ruby`, or `python`.
The first run fetches unkernel and needs the Rust targets `wasm32-unknown-unknown` and `wasm32-wasip1`.

| Variable | Effect |
| --- | --- |
| `UNKERNEL_DISKS=a.img:ro,b.img` | Attach files as disks. |
| `UNKERNEL_NET=1` | Attach the network. |
| `UNKERNEL_FORWARD=8080:80` | Forward a host port to the guest. |
| `UNKERNEL_SHARE=name=dir` | Share a host directory; `kwbox 9p name /mnt` mounts it in the guest. |
| `MEMORY_MIB=256` | Set the guest's memory. |

Alpine Linux boots from the release's image, and a data disk keeps its changes:

```sh
examples/unkernel/data-disk.sh data.img
UNKERNEL_NET=1 UNKERNEL_DISKS=examples/apps/cache/alpine.erofs:ro,data.img examples/unkernel/go/run.sh
```

`poweroff` or Ctrl-] ends the session.
unkernel is GPL-2.0, so it is fetched, never stored in this repository.

## Architecture

![Build and run time for unkernel on dewasm](assets/architecture.png)
