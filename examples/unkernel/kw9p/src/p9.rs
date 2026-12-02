//! A 9P2000.L server over the shares that `wasifs` reaches.
//! WASI has no owners or permission bits, so every file belongs to user and group 1000.
//! Those are the distribution images' user, as in unkernel's own host.
//! A mode set through `Tsetattr` or a create is kept in memory for the session.

use std::collections::BTreeMap;

use wasi::{Fd, Filestat};

use crate::wasifs::{
    self as fs, EBADF, EINVAL, ENAMETOOLONG, ENOENT, EOPNOTSUPP, EPERM, EPROTO, EROFS, EXDEV, Res,
};

pub const MSIZE: u32 = 131072;
const HDR: usize = 7;
const OWNER: u32 = 1000;

const RLERROR: u8 = 7;
const TSTATFS: u8 = 8;
const TLOPEN: u8 = 12;
const TLCREATE: u8 = 14;
const TSYMLINK: u8 = 16;
const TMKNOD: u8 = 18;
const TRENAME: u8 = 20;
const TREADLINK: u8 = 22;
const TGETATTR: u8 = 24;
const TSETATTR: u8 = 26;
const TXATTRWALK: u8 = 30;
const TXATTRCREATE: u8 = 32;
const TREADDIR: u8 = 40;
const TFSYNC: u8 = 50;
const TLOCK: u8 = 52;
const TGETLOCK: u8 = 54;
const TLINK: u8 = 70;
const TMKDIR: u8 = 72;
const TRENAMEAT: u8 = 74;
const TUNLINKAT: u8 = 76;
const TVERSION: u8 = 100;
const TAUTH: u8 = 102;
const TATTACH: u8 = 104;
const TFLUSH: u8 = 108;
const TWALK: u8 = 110;
const TREAD: u8 = 116;
const TWRITE: u8 = 118;
const TCLUNK: u8 = 120;
const TREMOVE: u8 = 122;

const QTDIR: u8 = 0x80;
const QTSYMLINK: u8 = 0x02;
const S_IFDIR: u32 = 0o040000;
const S_IFREG: u32 = 0o100000;
const S_IFLNK: u32 = 0o120000;
const P9_STATS_BASIC: u64 = 0x7ff;
const V9FS_MAGIC: u32 = 0x0102_1997;

const O_ACCMODE: u32 = 3;
const O_EXCL: u32 = 0o200;
const O_TRUNC: u32 = 0o1000;
const O_APPEND: u32 = 0o2000;
const AT_REMOVEDIR: u32 = 0x200;

const SETATTR_MODE: u32 = 1;
const SETATTR_SIZE: u32 = 8;
const SETATTR_ATIME: u32 = 16;
const SETATTR_MTIME: u32 = 32;
const SETATTR_ATIME_SET: u32 = 128;
const SETATTR_MTIME_SET: u32 = 256;

#[derive(Clone)]
pub struct Share {
    pub name: String,
    pub fd: Fd,
    pub read_only: bool,
}

struct Fid {
    share: usize,
    /// Relative to the share's root; "" is the root.
    path: String,
    open: Option<Fd>,
    append: bool,
}

pub struct Server {
    shares: Vec<Share>,
    msize: u32,
    fids: BTreeMap<u32, Fid>,
    /// Modes set during the session, by device and inode.
    modes: BTreeMap<(u64, u64), u32>,
}

impl Drop for Server {
    fn drop(&mut self) {
        for fid in self.fids.values() {
            if let Some(fd) = fid.open {
                fs::close(fd);
            }
        }
    }
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn bytes(&mut self, n: usize) -> Res<&'a [u8]> {
        let out = self.b.get(self.at..self.at + n).ok_or(EPROTO)?;
        self.at += n;
        Ok(out)
    }
    fn u8(&mut self) -> Res<u8> {
        Ok(self.bytes(1)?[0])
    }
    fn u16(&mut self) -> Res<u16> {
        Ok(u16::from_le_bytes(self.bytes(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Res<u32> {
        Ok(u32::from_le_bytes(self.bytes(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Res<u64> {
        Ok(u64::from_le_bytes(self.bytes(8)?.try_into().unwrap()))
    }
    fn str(&mut self) -> Res<&'a str> {
        let n = usize::from(self.u16()?);
        std::str::from_utf8(self.bytes(n)?).map_err(|_| EINVAL)
    }
}

#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn new() -> Writer {
        Writer(vec![0; HDR])
    }
    fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    fn u16(&mut self, v: u16) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u64(&mut self, v: u64) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn bytes(&mut self, b: &[u8]) -> &mut Self {
        self.0.extend_from_slice(b);
        self
    }
    fn str(&mut self, s: &[u8]) -> &mut Self {
        self.u16(s.len() as u16).bytes(s)
    }
    fn qid(&mut self, q: Qid) -> &mut Self {
        self.u8(q.kind).u32(q.version).u64(q.path)
    }
    fn finish(mut self, kind: u8, tag: u16) -> Vec<u8> {
        let n = self.0.len() as u32;
        self.0[0..4].copy_from_slice(&n.to_le_bytes());
        self.0[4] = kind;
        self.0[5..7].copy_from_slice(&tag.to_le_bytes());
        self.0
    }
}

#[derive(Clone, Copy)]
struct Qid {
    kind: u8,
    version: u32,
    path: u64,
}

fn inode(dev: u64, ino: u64) -> u64 {
    if dev == 0 { ino } else { (dev << 40) ^ ino }
}

fn qid_of(st: &Filestat) -> Qid {
    let kind = match st.filetype {
        wasi::FILETYPE_DIRECTORY => QTDIR,
        wasi::FILETYPE_SYMBOLIC_LINK => QTSYMLINK,
        _ => 0,
    };
    // A version that changes with the contents lets the guest's cache notice host changes.
    let version = ((st.mtim / 1000) as u32 ^ (st.size as u32).wrapping_mul(2654435761)) | 1;
    Qid {
        kind,
        version,
        path: inode(st.dev, st.ino),
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

fn check_name(name: &str) -> Res<()> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return Err(EINVAL);
    }
    if name.len() > 255 {
        return Err(ENAMETOOLONG);
    }
    Ok(())
}

/// The Linux `d_type` of a WASI file type.
fn dirent_type(t: u8) -> u8 {
    match t {
        1 => 6, // block device
        2 => 2, // character device
        3 => 4, // directory
        4 => 8, // regular file
        5 | 6 => 12,
        7 => 10, // symbolic link
        _ => 0,
    }
}

impl Server {
    pub fn new(shares: Vec<Share>) -> Server {
        Server {
            shares,
            msize: MSIZE,
            fids: BTreeMap::new(),
            modes: BTreeMap::new(),
        }
    }

    /// Answers one request with one reply.
    pub fn handle(&mut self, msg: &[u8]) -> Vec<u8> {
        let kind = msg[4];
        let tag = u16::from_le_bytes([msg[5], msg[6]]);
        let mut r = Reader { b: msg, at: HDR };
        let mut w = Writer::new();
        match self.dispatch(kind, &mut r, &mut w) {
            Ok(()) => w.finish(kind + 1, tag),
            Err(errno) => {
                let mut e = Writer::new();
                e.u32(errno);
                e.finish(RLERROR, tag)
            }
        }
    }

    fn fid(&self, fid: u32) -> Res<&Fid> {
        self.fids.get(&fid).ok_or(EBADF)
    }

    fn share(&self, f: &Fid) -> &Share {
        &self.shares[f.share]
    }

    fn writable(&self, f: &Fid) -> Res<()> {
        if self.share(f).read_only {
            Err(EROFS)
        } else {
            Ok(())
        }
    }

    fn mode_of(&self, st: &Filestat) -> u32 {
        let (kind, default) = match st.filetype {
            wasi::FILETYPE_DIRECTORY => (S_IFDIR, 0o755),
            wasi::FILETYPE_SYMBOLIC_LINK => (S_IFLNK, 0o777),
            _ => (S_IFREG, 0o644),
        };
        kind | self
            .modes
            .get(&(st.dev, st.ino))
            .copied()
            .unwrap_or(default)
    }

    fn remember_mode(&mut self, st: &Filestat, mode: u32) {
        self.modes.insert((st.dev, st.ino), mode & 0o7777);
    }

    fn dispatch(&mut self, kind: u8, r: &mut Reader, w: &mut Writer) -> Res<()> {
        match kind {
            TVERSION => {
                let msize = r.u32()?;
                let version = r.str()?;
                for f in std::mem::take(&mut self.fids).into_values() {
                    if let Some(fd) = f.open {
                        fs::close(fd);
                    }
                }
                self.msize = msize.min(MSIZE);
                let v: &[u8] = if version.starts_with("9P2000.L") {
                    b"9P2000.L"
                } else {
                    b"unknown"
                };
                w.u32(self.msize).str(v);
            }
            TATTACH => {
                let fid = r.u32()?;
                let _afid = r.u32()?;
                let _uname = r.str()?;
                let aname = r.str()?;
                let share = self
                    .shares
                    .iter()
                    .position(|s| s.name == aname)
                    .ok_or(ENOENT)?;
                let st = fs::lstat(self.shares[share].fd, "")?;
                self.fids.insert(
                    fid,
                    Fid {
                        share,
                        path: String::new(),
                        open: None,
                        append: false,
                    },
                );
                w.qid(qid_of(&st));
            }
            TAUTH | TXATTRWALK | TXATTRCREATE => return Err(EOPNOTSUPP),
            TMKNOD => return Err(EPERM),
            TFLUSH => {}
            TWALK => {
                let fid = r.u32()?;
                let newfid = r.u32()?;
                let n = r.u16()?;
                let f = self.fid(fid)?;
                let (share, dir) = (f.share, self.share(f).fd);
                let mut path = f.path.clone();
                let mut qids = Vec::new();
                for _ in 0..n {
                    let name = r.str()?;
                    if name == ".." {
                        path.truncate(path.rfind('/').unwrap_or(0));
                    } else {
                        check_name(name)?;
                        path = join(&path, name);
                    }
                    match fs::lstat(dir, &path) {
                        Ok(st) => qids.push(qid_of(&st)),
                        Err(e) if qids.is_empty() => return Err(e),
                        Err(_) => break,
                    }
                }
                if qids.len() == usize::from(n) {
                    if newfid != fid && self.fids.contains_key(&newfid) {
                        return Err(EINVAL);
                    }
                    let fid = Fid {
                        share,
                        path,
                        open: None,
                        append: false,
                    };
                    if let Some(fd) = self.fids.insert(newfid, fid).and_then(|old| old.open) {
                        fs::close(fd);
                    }
                }
                w.u16(qids.len() as u16);
                for q in qids {
                    w.qid(q);
                }
            }
            TGETATTR => {
                let f = self.fid(r.u32()?)?;
                let st = match f.open {
                    Some(fd) => fs::fstat(fd)?,
                    None => fs::lstat(self.share(f).fd, &f.path)?,
                };
                let ns = |t: u64| (t / 1_000_000_000, t % 1_000_000_000);
                let (a, m, c) = (ns(st.atim), ns(st.mtim), ns(st.ctim));
                w.u64(P9_STATS_BASIC)
                    .qid(qid_of(&st))
                    .u32(self.mode_of(&st));
                w.u32(OWNER).u32(OWNER).u64(st.nlink).u64(0).u64(st.size);
                w.u64(4096).u64(st.size.div_ceil(512));
                w.u64(a.0).u64(a.1).u64(m.0).u64(m.1).u64(c.0).u64(c.1);
                w.u64(0).u64(0).u64(0).u64(0);
            }
            TSETATTR => {
                let fid = r.u32()?;
                let valid = r.u32()?;
                let mode = r.u32()?;
                let _uid = r.u32()?;
                let _gid = r.u32()?;
                let size = r.u64()?;
                let (asec, ansec) = (r.u64()?, r.u64()?);
                let (msec, mnsec) = (r.u64()?, r.u64()?);
                let f = self.fid(fid)?;
                let (dir, path, open) = (self.share(f).fd, f.path.clone(), f.open);
                if valid & (SETATTR_SIZE | SETATTR_ATIME | SETATTR_MTIME) != 0 {
                    self.writable(f)?;
                }
                if valid & SETATTR_SIZE != 0 {
                    match open {
                        Some(fd) => fs::set_size(fd, size)?,
                        None => {
                            let fd = fs::open(dir, &path, 0, 0)?;
                            let res = fs::set_size(fd, size);
                            fs::close(fd);
                            res?;
                        }
                    }
                }
                let mut flags = 0;
                if valid & SETATTR_ATIME != 0 {
                    flags |= if valid & SETATTR_ATIME_SET != 0 {
                        wasi::FSTFLAGS_ATIM
                    } else {
                        wasi::FSTFLAGS_ATIM_NOW
                    };
                }
                if valid & SETATTR_MTIME != 0 {
                    flags |= if valid & SETATTR_MTIME_SET != 0 {
                        wasi::FSTFLAGS_MTIM
                    } else {
                        wasi::FSTFLAGS_MTIM_NOW
                    };
                }
                if flags != 0 {
                    let atim = asec * 1_000_000_000 + ansec;
                    let mtim = msec * 1_000_000_000 + mnsec;
                    fs::set_times(dir, &path, atim, mtim, flags)?;
                }
                if valid & SETATTR_MODE != 0 {
                    let st = fs::lstat(dir, &path)?;
                    self.remember_mode(&st, mode);
                }
            }
            TLOPEN => {
                let fid = r.u32()?;
                let flags = r.u32()?;
                let f = self.fid(fid)?;
                if flags & O_ACCMODE != 0 || flags & O_TRUNC != 0 {
                    self.writable(f)?;
                }
                let dir = self.share(f).fd;
                let st = fs::lstat(dir, &f.path)?;
                let oflags = if st.filetype == wasi::FILETYPE_DIRECTORY {
                    wasi::OFLAGS_DIRECTORY
                } else if flags & O_TRUNC != 0 {
                    wasi::OFLAGS_TRUNC
                } else {
                    0
                };
                let fd = fs::open(dir, &f.path, oflags, 0)?;
                let f = self.fids.get_mut(&fid).unwrap();
                if let Some(old) = f.open.replace(fd) {
                    fs::close(old);
                }
                f.append = flags & O_APPEND != 0;
                w.qid(qid_of(&st)).u32(self.msize - 24);
            }
            TLCREATE => {
                let fid = r.u32()?;
                let name = r.str()?;
                let flags = r.u32()?;
                let mode = r.u32()?;
                let _gid = r.u32()?;
                check_name(name)?;
                let f = self.fid(fid)?;
                self.writable(f)?;
                let dir = self.share(f).fd;
                let path = join(&f.path, name);
                let mut oflags = wasi::OFLAGS_CREAT;
                if flags & O_EXCL != 0 {
                    oflags |= wasi::OFLAGS_EXCL;
                }
                if flags & O_TRUNC != 0 {
                    oflags |= wasi::OFLAGS_TRUNC;
                }
                let fd = fs::open(dir, &path, oflags, 0)?;
                let st = fs::fstat(fd)?;
                self.remember_mode(&st, mode);
                let f = self.fids.get_mut(&fid).unwrap();
                if let Some(old) = f.open.replace(fd) {
                    fs::close(old);
                }
                f.path = path;
                f.append = flags & O_APPEND != 0;
                w.qid(qid_of(&st)).u32(self.msize - 24);
            }
            TREAD => {
                let f = self.fid(r.u32()?)?;
                let offset = r.u64()?;
                let count = r.u32()?.min(self.msize - 11) as usize;
                let fd = f.open.ok_or(EBADF)?;
                let mut data = vec![0u8; count];
                let n = fs::pread(fd, &mut data, offset)?;
                w.u32(n as u32).bytes(&data[..n]);
            }
            TWRITE => {
                let f = self.fid(r.u32()?)?;
                let mut offset = r.u64()?;
                let count = r.u32()? as usize;
                let data = r.bytes(count)?;
                self.writable(f)?;
                let fd = f.open.ok_or(EBADF)?;
                if f.append {
                    offset = fs::fstat(fd)?.size;
                }
                let n = fs::pwrite(fd, data, offset)?;
                w.u32(n as u32);
            }
            TCLUNK => {
                let f = self.fids.remove(&r.u32()?).ok_or(EBADF)?;
                if let Some(fd) = f.open {
                    fs::close(fd);
                }
            }
            TREMOVE => {
                let f = self.fids.remove(&r.u32()?).ok_or(EBADF)?;
                if let Some(fd) = f.open {
                    fs::close(fd);
                }
                let share = &self.shares[f.share];
                if share.read_only {
                    return Err(EROFS);
                }
                let st = fs::lstat(share.fd, &f.path)?;
                if st.filetype == wasi::FILETYPE_DIRECTORY {
                    fs::rmdir(share.fd, &f.path)?;
                } else {
                    fs::unlink(share.fd, &f.path)?;
                }
            }
            TREADDIR => {
                let f = self.fid(r.u32()?)?;
                let offset = r.u64()?;
                let count = r.u32()?.min(self.msize - 11) as usize;
                let fd = f.open.ok_or(EBADF)?;
                let entries = read_dir(fd, offset, count)?;
                w.u32(entries.len() as u32).bytes(&entries);
            }
            TMKDIR => {
                let f = self.fid(r.u32()?)?;
                let name = r.str()?;
                let mode = r.u32()?;
                let _gid = r.u32()?;
                check_name(name)?;
                self.writable(f)?;
                let dir = self.share(f).fd;
                let path = join(&f.path, name);
                fs::mkdir(dir, &path)?;
                let st = fs::lstat(dir, &path)?;
                self.remember_mode(&st, mode);
                w.qid(qid_of(&st));
            }
            TUNLINKAT => {
                let f = self.fid(r.u32()?)?;
                let name = r.str()?;
                let flags = r.u32()?;
                check_name(name)?;
                self.writable(f)?;
                let path = join(&f.path, name);
                if flags & AT_REMOVEDIR != 0 {
                    fs::rmdir(self.share(f).fd, &path)?;
                } else {
                    fs::unlink(self.share(f).fd, &path)?;
                }
            }
            TRENAMEAT => {
                let from_dir = self.fid(r.u32()?)?;
                let from_name = r.str()?;
                let to_dir = self.fid(r.u32()?)?;
                let to_name = r.str()?;
                check_name(from_name)?;
                check_name(to_name)?;
                if from_dir.share != to_dir.share {
                    return Err(EXDEV);
                }
                self.writable(from_dir)?;
                let (from, to) = (join(&from_dir.path, from_name), join(&to_dir.path, to_name));
                fs::rename(self.share(from_dir).fd, &from, &to)?;
            }
            TRENAME => {
                let f = self.fid(r.u32()?)?;
                let to_dir = self.fid(r.u32()?)?;
                let to_name = r.str()?;
                check_name(to_name)?;
                if f.share != to_dir.share {
                    return Err(EXDEV);
                }
                self.writable(f)?;
                let to = join(&to_dir.path, to_name);
                fs::rename(self.share(f).fd, &f.path, &to)?;
            }
            TSYMLINK => {
                let f = self.fid(r.u32()?)?;
                let name = r.str()?;
                let target = r.str()?;
                let _gid = r.u32()?;
                check_name(name)?;
                self.writable(f)?;
                let dir = self.share(f).fd;
                let path = join(&f.path, name);
                fs::symlink(target, dir, &path)?;
                w.qid(qid_of(&fs::lstat(dir, &path)?));
            }
            TREADLINK => {
                let f = self.fid(r.u32()?)?;
                let target = fs::readlink(self.share(f).fd, &f.path)?;
                w.str(&target);
            }
            TLINK => {
                let dir = self.fid(r.u32()?)?;
                let f = self.fid(r.u32()?)?;
                let name = r.str()?;
                check_name(name)?;
                if dir.share != f.share {
                    return Err(EXDEV);
                }
                self.writable(f)?;
                fs::link(self.share(f).fd, &f.path, &join(&dir.path, name))?;
            }
            TSTATFS => {
                self.fid(r.u32()?)?;
                // WASI reports no free space, so the numbers only have to look plausible.
                w.u32(V9FS_MAGIC)
                    .u32(4096)
                    .u64(1 << 28)
                    .u64(1 << 27)
                    .u64(1 << 27);
                w.u64(1 << 24).u64(1 << 23).u64(0).u32(255);
            }
            TFSYNC => {
                let f = self.fid(r.u32()?)?;
                if let Some(fd) = f.open {
                    fs::sync(fd)?;
                }
            }
            TLOCK => {
                // A lock always succeeds: nothing else on the host takes 9p locks.
                w.u8(0);
            }
            TGETLOCK => {
                let _fid = r.u32()?;
                let _kind = r.u8()?;
                let (start, length, proc_id) = (r.u64()?, r.u64()?, r.u32()?);
                let client = r.str()?;
                // F_UNLCK: nothing holds a conflicting lock.
                w.u8(2)
                    .u64(start)
                    .u64(length)
                    .u32(proc_id)
                    .str(client.as_bytes());
            }
            _ => return Err(EOPNOTSUPP),
        }
        Ok(())
    }
}

/// The `Rreaddir` entries from the WASI cookie `offset` on, at most `count` bytes of them.
/// Each entry's offset is the WASI cookie of the entry after it.
fn read_dir(fd: Fd, offset: u64, count: usize) -> Res<Vec<u8>> {
    let mut out = Writer::default();
    let mut cookie = offset;
    let mut buf = vec![0u8; 16384];
    loop {
        let n = fs::readdir(fd, &mut buf, cookie)?;
        let mut at = 0;
        let mut progress = false;
        while at + 24 <= n {
            let next = u64::from_le_bytes(buf[at..at + 8].try_into().unwrap());
            let ino = u64::from_le_bytes(buf[at + 8..at + 16].try_into().unwrap());
            let len = u32::from_le_bytes(buf[at + 16..at + 20].try_into().unwrap()) as usize;
            let kind = buf[at + 20];
            if at + 24 + len > n {
                break;
            }
            let name = &buf[at + 24..at + 24 + len];
            if out.0.len() + 13 + 8 + 1 + 2 + len > count {
                return Ok(out.0);
            }
            let qkind = match kind {
                3 => QTDIR,
                7 => QTSYMLINK,
                _ => 0,
            };
            out.qid(Qid {
                kind: qkind,
                version: 0,
                path: ino,
            })
            .u64(next)
            .u8(dirent_type(kind))
            .str(name);
            cookie = next;
            at += 24 + len;
            progress = true;
        }
        // A buffer that came back short holds the end of the directory.
        if n < buf.len() {
            return Ok(out.0);
        }
        if !progress {
            buf.resize(buf.len() * 2, 0);
        }
    }
}
