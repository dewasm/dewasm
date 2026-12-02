//! The file operations of the 9p server, as `wasi_snapshot_preview1` calls.
//! Every path is relative to a preopened directory, so nothing reaches outside a share.
//! Errors are the Linux error numbers that 9P2000.L sends.

use wasi::{Errno, Fd, Filestat};

pub type Res<T> = Result<T, u32>;

pub const EPERM: u32 = 1;
pub const ENOENT: u32 = 2;
pub const EIO: u32 = 5;
pub const EBADF: u32 = 9;
pub const EXDEV: u32 = 18;
pub const EINVAL: u32 = 22;
pub const EROFS: u32 = 30;
pub const ENAMETOOLONG: u32 = 36;
pub const EPROTO: u32 = 71;
pub const EOPNOTSUPP: u32 = 95;

const ALL_RIGHTS: wasi::Rights = 0x1fff_ffff;

/// Maps a WASI error number to the Linux one.
fn linux(e: Errno) -> u32 {
    match e.raw() {
        1 => 7,       // 2big
        2 => 13,      // acces
        6 => 11,      // again
        8 => EBADF,   // badf
        10 => 16,     // busy
        20 => 17,     // exist
        22 => 27,     // fbig
        25 => 84,     // ilseq
        28 => EINVAL, // inval
        29 => EIO,    // io
        31 => 21,     // isdir
        32 => 40,     // loop
        33 => 24,     // mfile
        34 => 31,     // mlink
        37 => ENAMETOOLONG,
        43 => 19, // nodev
        44 => ENOENT,
        48 => 12, // nomem
        51 => 28, // nospc
        52 => 38, // nosys
        54 => 20, // notdir
        55 => 39, // notempty
        58 => EOPNOTSUPP,
        61 => 75, // overflow
        63 => EPERM,
        64 => 32, // pipe
        69 => EROFS,
        70 => 29, // spipe
        74 => 26, // txtbsy
        75 => EXDEV,
        76 => 13, // notcapable
        _ => EIO,
    }
}

fn wrap<T>(r: Result<T, Errno>) -> Res<T> {
    r.map_err(linux)
}

/// A WASI path for a path relative to a share's root, where "" is the root itself.
fn p(path: &str) -> &str {
    if path.is_empty() { "." } else { path }
}

/// The preopened directories, by name without the leading slash.
pub fn preopens() -> Vec<(String, Fd)> {
    let mut out = Vec::new();
    for fd in 3.. {
        let Ok(pre) = (unsafe { wasi::fd_prestat_get(fd) }) else {
            break;
        };
        if pre.tag != 0 {
            continue;
        }
        let len = unsafe { pre.u.dir.pr_name_len };
        let mut name = vec![0u8; len];
        if unsafe { wasi::fd_prestat_dir_name(fd, name.as_mut_ptr(), len) }.is_err() {
            continue;
        }
        let name = String::from_utf8_lossy(&name);
        out.push((
            name.trim_start_matches('/')
                .trim_end_matches('\0')
                .to_string(),
            fd,
        ));
    }
    out
}

/// The attributes of a path, not following a final symbolic link.
pub fn lstat(dir: Fd, path: &str) -> Res<Filestat> {
    wrap(unsafe { wasi::path_filestat_get(dir, 0, p(path)) })
}

pub fn fstat(fd: Fd) -> Res<Filestat> {
    wrap(unsafe { wasi::fd_filestat_get(fd) })
}

pub fn open(dir: Fd, path: &str, oflags: wasi::Oflags, fdflags: wasi::Fdflags) -> Res<Fd> {
    // WASI refuses a directory opened with the right to write, as EISDIR.
    let rights = if oflags & wasi::OFLAGS_DIRECTORY != 0 {
        ALL_RIGHTS & !wasi::RIGHTS_FD_WRITE
    } else {
        ALL_RIGHTS
    };
    wrap(unsafe { wasi::path_open(dir, 0, p(path), oflags, rights, ALL_RIGHTS, fdflags) })
}

pub fn close(fd: Fd) {
    let _ = unsafe { wasi::fd_close(fd) };
}

pub fn pread(fd: Fd, buf: &mut [u8], offset: u64) -> Res<usize> {
    let iov = [wasi::Iovec {
        buf: buf.as_mut_ptr(),
        buf_len: buf.len(),
    }];
    wrap(unsafe { wasi::fd_pread(fd, &iov, offset) })
}

pub fn pwrite(fd: Fd, buf: &[u8], offset: u64) -> Res<usize> {
    let iov = [wasi::Ciovec {
        buf: buf.as_ptr(),
        buf_len: buf.len(),
    }];
    wrap(unsafe { wasi::fd_pwrite(fd, &iov, offset) })
}

pub fn readdir(fd: Fd, buf: &mut [u8], cookie: u64) -> Res<usize> {
    wrap(unsafe { wasi::fd_readdir(fd, buf.as_mut_ptr(), buf.len(), cookie) })
}

pub fn set_size(fd: Fd, size: u64) -> Res<()> {
    wrap(unsafe { wasi::fd_filestat_set_size(fd, size) })
}

pub fn set_times(dir: Fd, path: &str, atim: u64, mtim: u64, flags: wasi::Fstflags) -> Res<()> {
    wrap(unsafe { wasi::path_filestat_set_times(dir, 0, p(path), atim, mtim, flags) })
}

pub fn sync(fd: Fd) -> Res<()> {
    wrap(unsafe { wasi::fd_sync(fd) })
}

pub fn mkdir(dir: Fd, path: &str) -> Res<()> {
    wrap(unsafe { wasi::path_create_directory(dir, path) })
}

pub fn rmdir(dir: Fd, path: &str) -> Res<()> {
    wrap(unsafe { wasi::path_remove_directory(dir, path) })
}

pub fn unlink(dir: Fd, path: &str) -> Res<()> {
    wrap(unsafe { wasi::path_unlink_file(dir, path) })
}

pub fn rename(dir: Fd, from: &str, to: &str) -> Res<()> {
    wrap(unsafe { wasi::path_rename(dir, from, dir, to) })
}

pub fn symlink(target: &str, dir: Fd, path: &str) -> Res<()> {
    wrap(unsafe { wasi::path_symlink(target, dir, path) })
}

pub fn link(dir: Fd, from: &str, to: &str) -> Res<()> {
    wrap(unsafe { wasi::path_link(dir, 0, from, dir, to) })
}

pub fn readlink(dir: Fd, path: &str) -> Res<Vec<u8>> {
    let mut buf = vec![0u8; 4096];
    let n = wrap(unsafe { wasi::path_readlink(dir, path, buf.as_mut_ptr(), buf.len()) })?;
    buf.truncate(n);
    Ok(buf)
}
