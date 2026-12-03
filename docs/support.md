# Backend Support Matrix

<!-- AUTO-GENERATED from the backend declarations; do not edit by hand. Regenerate: cargo xtask update-support-docs -->

The specification harness allows a skipped test only for a feature not `Supported` here.
An unattributable failure is treated as a bug.
Flipping a feature to supported turns its remaining skips into hard failures until the tests pass.

## Features

These are the features a backend can meaningfully differ on.
The core rejects every other `Feature` variant for every backend.

| Feature | `ruby` | `bash` | `python` | `perl` | `go` | `java` | `codon` | `spinel` | `elisp` |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Imported globals (wasm 1.0) | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| Imported memories (wasm 1.0) | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| Imported tables (wasm 1.0) | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| Multiple tables | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| Bulk table operations / passive element segments | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| Floating-point (wasm 1.0) | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| Exception handling | ✅ | ❌ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |
| Tail calls | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |

## WASI Preview 1

The table is derived from the runtime units.
An unimplemented function resolves to a stub that returns `ENOSYS`.
`—` marks the functions out of scope: the socket functions and `proc_raise`.
No toolchain output calls them.

| Function | `ruby` | `bash` | `python` | `perl` | `go` | `java` | `codon` | `spinel` | `elisp` |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `args_get` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `args_sizes_get` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `environ_get` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `environ_sizes_get` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `clock_res_get` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `clock_time_get` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `fd_advise` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `fd_allocate` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `fd_close` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `fd_datasync` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `fd_fdstat_get` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `fd_fdstat_set_flags` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `fd_fdstat_set_rights` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `fd_filestat_get` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `fd_filestat_set_size` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `fd_filestat_set_times` | ✅ | ❌ (ENOSYS) | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `fd_pread` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `fd_prestat_get` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `fd_prestat_dir_name` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `fd_pwrite` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `fd_read` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `fd_readdir` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `fd_renumber` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `fd_seek` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `fd_sync` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `fd_tell` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `fd_write` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `path_create_directory` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `path_filestat_get` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `path_filestat_set_times` | ✅ | ❌ (ENOSYS) | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `path_link` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `path_open` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `path_readlink` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `path_remove_directory` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `path_rename` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `path_symlink` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `path_unlink_file` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `poll_oneoff` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ (ENOSYS) |
| `proc_exit` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `proc_raise` | — | — | — | — | — | — | — | — | — |
| `random_get` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `sched_yield` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `sock_accept` | — | — | — | — | — | — | — | — | — |
| `sock_recv` | — | — | — | — | — | — | — | — | — |
| `sock_send` | — | — | — | — | — | — | — | — | — |
| `sock_shutdown` | — | — | — | — | — | — | — | — | — |
