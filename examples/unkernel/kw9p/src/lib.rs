//! A host side for unkernel's vsock device that serves host directories over 9p.
//!
//! The guest's `kwbox 9p NAME MOUNTPOINT` connects to vsock port 564 of the host (CID 2).
//! It then mounts NAME with 9P2000.L over that stream.
//! Each WASI preopen `/NAME` is a share; `KW9P_READONLY=NAME,...` makes shares read-only.
//! The host copies each guest packet (44-byte header, then payload) to `kw9p_buf`.
//! It then calls `kw9p_input`; `kw9p_output` places the next packet for the guest there.
//! Every call answers at once, so the module needs no timer and no thread.

mod p9;
mod wasifs;

use std::cell::UnsafeCell;
use std::collections::{BTreeMap, VecDeque};

const HOST_CID: u64 = 2;
const P9_PORT: u32 = 564;
const HEADER: usize = 44;
const MAX_PAYLOAD: usize = 65536;
const BUF_SIZE: usize = HEADER + MAX_PAYLOAD;
/// The receive buffer the module announces; it parses data as it arrives.
const RX_BUFFER: u32 = 1 << 20;

const TYPE_STREAM: u16 = 1;
const OP_REQUEST: u16 = 1;
const OP_RESPONSE: u16 = 2;
const OP_RST: u16 = 3;
const OP_SHUTDOWN: u16 = 4;
const OP_RW: u16 = 5;
const OP_CREDIT_UPDATE: u16 = 6;
const OP_CREDIT_REQUEST: u16 = 7;

struct Global<T>(UnsafeCell<T>);

// The module runs on one thread: the host calls its exports one at a time.
unsafe impl<T> Sync for Global<T> {}

static BUF: Global<[u8; BUF_SIZE]> = Global(UnsafeCell::new([0; BUF_SIZE]));
static STATE: Global<Option<Vsock>> = Global(UnsafeCell::new(None));

fn state() -> &'static mut Vsock {
    unsafe { (*STATE.0.get()).as_mut().expect("kw9p_init was not called") }
}

fn buf() -> &'static mut [u8; BUF_SIZE] {
    unsafe { &mut *BUF.0.get() }
}

/// `rx_max` is the largest packet the guest takes, header included.
#[unsafe(no_mangle)]
pub extern "C" fn kw9p_init(guest_cid: u32, rx_max: u32) {
    let read_only = std::env::var("KW9P_READONLY").unwrap_or_default();
    let read_only: Vec<&str> = read_only.split(',').collect();
    let shares = wasifs::preopens()
        .into_iter()
        .map(|(name, fd)| p9::Share {
            read_only: read_only.contains(&name.as_str()),
            name,
            fd,
        })
        .collect();
    let max_payload = if rx_max as usize > HEADER {
        (rx_max as usize - HEADER).min(MAX_PAYLOAD)
    } else {
        16384
    };
    let v = Vsock {
        guest_cid: u64::from(guest_cid),
        max_payload,
        shares,
        conns: BTreeMap::new(),
        out: VecDeque::new(),
    };
    unsafe { *STATE.0.get() = Some(v) }
}

#[unsafe(no_mangle)]
pub extern "C" fn kw9p_buf() -> *mut u8 {
    buf().as_mut_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn kw9p_input(len: u32) {
    let pkt = buf()[..(len as usize).min(BUF_SIZE)].to_vec();
    if pkt.len() >= HEADER {
        state().input(&pkt);
    }
}

/// The length of the next packet for the guest, or 0.
#[unsafe(no_mangle)]
pub extern "C" fn kw9p_pending() -> u32 {
    state().out.front().map_or(0, |p| p.len() as u32)
}

/// Places the next packet for the guest in the buffer and returns its length, or -1.
#[unsafe(no_mangle)]
pub extern "C" fn kw9p_output() -> i32 {
    match state().out.pop_front() {
        Some(p) => {
            buf()[..p.len()].copy_from_slice(&p);
            p.len() as i32
        }
        None => -1,
    }
}

struct Header {
    src_cid: u64,
    dst_cid: u64,
    src_port: u32,
    dst_port: u32,
    len: u32,
    kind: u16,
    op: u16,
    buf_alloc: u32,
    fwd_cnt: u32,
}

impl Header {
    fn parse(p: &[u8]) -> Header {
        let u32_at = |i: usize| u32::from_le_bytes(p[i..i + 4].try_into().unwrap());
        Header {
            src_cid: u64::from_le_bytes(p[0..8].try_into().unwrap()),
            dst_cid: u64::from_le_bytes(p[8..16].try_into().unwrap()),
            src_port: u32_at(16),
            dst_port: u32_at(20),
            len: u32_at(24),
            kind: u16::from_le_bytes([p[28], p[29]]),
            op: u16::from_le_bytes([p[30], p[31]]),
            buf_alloc: u32_at(36),
            fwd_cnt: u32_at(40),
        }
    }
}

struct Conn {
    server: p9::Server,
    /// Bytes of a 9p message still being received.
    rx: Vec<u8>,
    /// Bytes received in all, as the credit protocol counts them.
    rx_cnt: u32,
    /// Bytes sent in all, and what the guest last reported.
    tx_cnt: u32,
    peer_buf: u32,
    peer_fwd: u32,
    tx: VecDeque<u8>,
    credit_asked: bool,
}

struct Vsock {
    guest_cid: u64,
    max_payload: usize,
    shares: Vec<p9::Share>,
    /// Connections by the guest's port.
    conns: BTreeMap<u32, Conn>,
    out: VecDeque<Vec<u8>>,
}

impl Vsock {
    fn send(&mut self, guest_port: u32, op: u16, flags: u32, fwd_cnt: u32, payload: &[u8]) {
        let mut p = Vec::with_capacity(HEADER + payload.len());
        p.extend_from_slice(&HOST_CID.to_le_bytes());
        p.extend_from_slice(&self.guest_cid.to_le_bytes());
        p.extend_from_slice(&P9_PORT.to_le_bytes());
        p.extend_from_slice(&guest_port.to_le_bytes());
        p.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        p.extend_from_slice(&TYPE_STREAM.to_le_bytes());
        p.extend_from_slice(&op.to_le_bytes());
        p.extend_from_slice(&flags.to_le_bytes());
        p.extend_from_slice(&RX_BUFFER.to_le_bytes());
        p.extend_from_slice(&fwd_cnt.to_le_bytes());
        p.extend_from_slice(payload);
        self.out.push_back(p);
    }

    fn reset(&mut self, h: &Header) {
        let mut p = Vec::with_capacity(HEADER);
        p.extend_from_slice(&h.dst_cid.to_le_bytes());
        p.extend_from_slice(&h.src_cid.to_le_bytes());
        p.extend_from_slice(&h.dst_port.to_le_bytes());
        p.extend_from_slice(&h.src_port.to_le_bytes());
        p.extend_from_slice(&0u32.to_le_bytes());
        p.extend_from_slice(&TYPE_STREAM.to_le_bytes());
        p.extend_from_slice(&OP_RST.to_le_bytes());
        p.extend_from_slice(&[0; 12]);
        self.out.push_back(p);
    }

    fn input(&mut self, pkt: &[u8]) {
        let h = Header::parse(pkt);
        if h.kind != TYPE_STREAM || h.dst_cid != HOST_CID {
            return;
        }
        let data = &pkt[HEADER..(HEADER + h.len as usize).min(pkt.len())];
        if h.op == OP_REQUEST {
            if h.dst_port != P9_PORT {
                self.reset(&h);
                return;
            }
            let conn = Conn {
                server: p9::Server::new(self.shares.clone()),
                rx: Vec::new(),
                rx_cnt: 0,
                tx_cnt: 0,
                peer_buf: h.buf_alloc,
                peer_fwd: h.fwd_cnt,
                tx: VecDeque::new(),
                credit_asked: false,
            };
            self.conns.insert(h.src_port, conn);
            self.send(h.src_port, OP_RESPONSE, 0, 0, &[]);
            return;
        }
        if h.dst_port != P9_PORT || !self.conns.contains_key(&h.src_port) {
            if h.op != OP_RST {
                self.reset(&h);
            }
            return;
        }
        match h.op {
            OP_RST => {
                self.conns.remove(&h.src_port);
                return;
            }
            OP_SHUTDOWN => {
                self.conns.remove(&h.src_port);
                self.reset(&h);
                return;
            }
            _ => {}
        }
        let conn = self.conns.get_mut(&h.src_port).unwrap();
        conn.peer_buf = h.buf_alloc;
        conn.peer_fwd = h.fwd_cnt;
        conn.credit_asked = false;
        match h.op {
            OP_RW => {
                conn.rx.extend_from_slice(data);
                conn.rx_cnt = conn.rx_cnt.wrapping_add(data.len() as u32);
                if !self.serve(h.src_port) {
                    self.conns.remove(&h.src_port);
                    self.reset(&h);
                    return;
                }
            }
            OP_CREDIT_REQUEST => {
                let fwd = conn.rx_cnt;
                self.send(h.src_port, OP_CREDIT_UPDATE, 0, fwd, &[]);
            }
            _ => {}
        }
        self.flush(h.src_port);
    }

    /// Answers every complete 9p message received; false on a malformed stream.
    fn serve(&mut self, port: u32) -> bool {
        let conn = self.conns.get_mut(&port).unwrap();
        let mut at = 0;
        while conn.rx.len() - at >= 4 {
            let size = u32::from_le_bytes(conn.rx[at..at + 4].try_into().unwrap()) as usize;
            if size < 7 || size > p9::MSIZE as usize + 4096 {
                return false;
            }
            if conn.rx.len() - at < size {
                break;
            }
            let reply = conn.server.handle(&conn.rx[at..at + size]);
            conn.tx.extend(reply);
            at += size;
        }
        conn.rx.drain(..at);
        true
    }

    /// Sends what the guest's credit allows, and asks for more credit when it runs out.
    fn flush(&mut self, port: u32) {
        loop {
            let max_payload = self.max_payload;
            let conn = self.conns.get_mut(&port).unwrap();
            if conn.tx.is_empty() {
                return;
            }
            let in_flight = conn.tx_cnt.wrapping_sub(conn.peer_fwd);
            let credit = conn.peer_buf.saturating_sub(in_flight) as usize;
            let fwd = conn.rx_cnt;
            if credit == 0 {
                if !conn.credit_asked {
                    conn.credit_asked = true;
                    self.send(port, OP_CREDIT_REQUEST, 0, fwd, &[]);
                }
                return;
            }
            let n = credit.min(max_payload).min(conn.tx.len());
            let chunk: Vec<u8> = conn.tx.drain(..n).collect();
            conn.tx_cnt = conn.tx_cnt.wrapping_add(n as u32);
            self.send(port, OP_RW, 0, fwd, &chunk);
        }
    }
}
