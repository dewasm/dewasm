//! A user-mode network for a guest that sends Ethernet frames, in the shape of QEMU's slirp.
//!
//! The guest is 10.0.2.15.
//! The gateway is 10.0.2.2, which stands for the host's loopback.
//! The DNS server is 10.0.2.3, which stands for the host's resolver.
//! The guest's TCP connections and UDP flows become non-blocking host sockets.
//! The host opens them through the `slirp_host` imports.
//! The host calls `slirp_poll` after it passes in frames, and when a socket changes state.
//! It also calls it once the delay that the last `slirp_poll` returned has passed.

use std::cell::UnsafeCell;
use std::collections::{BTreeMap, VecDeque};

use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{Checksum, Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::tcp;
use smoltcp::time::Instant;
use smoltcp::wire::{EthernetAddress, HardwareAddress, IpAddress, IpCidr, IpListenEndpoint};

#[link(wasm_import_module = "slirp_host")]
unsafe extern "C" {
    /// Starts a TCP connection (`kind` 0), or opens a connected datagram socket.
    /// The datagram socket is for UDP (`kind` 1) or for ICMP echo (`kind` 2, port 0).
    /// An ICMP echo datagram is the ICMP message itself.
    /// The address is an IPv4 address as a big-endian number.
    /// Returns a handle, or -1.
    fn sock_open(kind: i32, ip: u32, port: i32) -> i32;
    /// Listens for TCP connections on the host's loopback.
    /// Returns a handle, or -1.
    fn sock_listen(port: i32) -> i32;
    /// Takes one waiting connection as a connected handle; -1 means none now.
    fn sock_accept(h: i32) -> i32;
    /// 0 while connecting, 1 when connected, -1 when the connection failed.
    fn sock_status(h: i32) -> i32;
    /// Takes up to `len` bytes, or one whole datagram.
    /// Returns the count taken, or -1.
    fn sock_send(h: i32, ptr: *const u8, len: usize) -> i32;
    /// Gives up to `max` bytes, or one datagram.
    /// Returns the count given; 0 means none now, -1 the end of the stream, and -2 an error.
    fn sock_recv(h: i32, ptr: *mut u8, max: usize) -> i32;
    /// Ends the sending half of a connection once the bytes already taken are sent.
    fn sock_shutdown(h: i32);
    fn sock_close(h: i32);
}

const GUEST: u32 = 0x0a00_020f;
const GATEWAY: u32 = 0x0a00_0202;
const DNS: u32 = 0x0a00_0203;
const LOOPBACK: u32 = 0x7f00_0001;
const NETMASK: u32 = 0xffff_ff00;
const GATEWAY_MAC: [u8; 6] = [0x52, 0x55, 0x0a, 0x00, 0x02, 0x02];
const TCP_BUFFER: usize = 128 * 1024;
const UDP_IDLE_MS: i64 = 60_000;
const KIND_TCP: i32 = 0;
const KIND_UDP: i32 = 1;
const KIND_ICMP: i32 = 2;
const FIRST_EPHEMERAL_PORT: u16 = 49152;

/// One frame crosses the module boundary through this buffer, in either direction.
const BUF_SIZE: usize = 65536;

struct Global<T>(UnsafeCell<T>);

// The module runs on one thread: the host calls its exports one at a time.
unsafe impl<T> Sync for Global<T> {}

static BUF: Global<[u8; BUF_SIZE]> = Global(UnsafeCell::new([0; BUF_SIZE]));
static STATE: Global<Option<Slirp>> = Global(UnsafeCell::new(None));

fn state() -> &'static mut Slirp {
    unsafe {
        (*STATE.0.get())
            .as_mut()
            .expect("slirp_init was not called")
    }
}

fn buf() -> &'static mut [u8; BUF_SIZE] {
    unsafe { &mut *BUF.0.get() }
}

#[unsafe(no_mangle)]
pub extern "C" fn slirp_init(dns: u32, seed: u64, now_ms: u64) {
    let slirp = Slirp::new(dns, seed, Instant::from_millis(now_ms as i64));
    unsafe { *STATE.0.get() = Some(slirp) }
}

/// The address of the frame buffer, `BUF_SIZE` bytes long.
#[unsafe(no_mangle)]
pub extern "C" fn slirp_buf() -> *mut u8 {
    buf().as_mut_ptr()
}

/// Takes a frame the guest sent, placed in the frame buffer.
#[unsafe(no_mangle)]
pub extern "C" fn slirp_input(len: u32) {
    let frame = buf()[..(len as usize).min(BUF_SIZE)].to_vec();
    state().input(frame);
}

/// Places the next frame for the guest in the frame buffer and returns its length, or -1.
#[unsafe(no_mangle)]
pub extern "C" fn slirp_output() -> i32 {
    match state().dev.tx.pop_front() {
        Some(f) => {
            buf()[..f.len()].copy_from_slice(&f);
            f.len() as i32
        }
        None => -1,
    }
}

/// Forwards TCP connections to the host's loopback port to the guest's port.
/// Returns 0, or -1.
#[unsafe(no_mangle)]
pub extern "C" fn slirp_forward(host_port: u32, guest_port: u32) -> i32 {
    let host = unsafe { sock_listen(host_port as i32) };
    if host < 0 {
        return -1;
    }
    state().listeners.push(Listener {
        host,
        guest_port: guest_port as u16,
    });
    0
}

/// Moves every connection forward.
/// Returns the milliseconds until the next call is due, or -1.
#[unsafe(no_mangle)]
pub extern "C" fn slirp_poll(now_ms: u64) -> i64 {
    state().poll(Instant::from_millis(now_ms as i64))
}

/// The frames between the guest and the TCP/IP stack.
#[derive(Default)]
struct Queues {
    /// Frames from the guest, for the stack.
    rx: VecDeque<Vec<u8>>,
    /// Frames for the guest.
    tx: VecDeque<Vec<u8>>,
}

struct Rx(Vec<u8>);
struct Tx<'a>(&'a mut VecDeque<Vec<u8>>);

impl RxToken for Rx {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}

impl TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut frame = vec![0; len];
        let r = f(&mut frame);
        self.0.push_back(frame);
        r
    }
}

impl Device for Queues {
    type RxToken<'a> = Rx;
    type TxToken<'a> = Tx<'a>;

    fn receive(&mut self, _: Instant) -> Option<(Rx, Tx<'_>)> {
        let frame = self.rx.pop_front()?;
        Some((Rx(frame), Tx(&mut self.tx)))
    }

    fn transmit(&mut self, _: Instant) -> Option<Tx<'_>> {
        Some(Tx(&mut self.tx))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ethernet;
        caps.max_transmission_unit = 1514;
        // The guest's driver leaves TCP checksums to the device, so its segments carry none.
        caps.checksum.tcp = Checksum::Tx;
        caps
    }
}

/// A guest-side flow: the guest's port, then the address and port it sent to.
type Key = (u16, u32, u16);

struct Conn {
    host: i32,
    /// Set once the host connection is up and the guest's SYN went to this socket.
    sock: Option<SocketHandle>,
    /// The guest's SYN, held until the host connection is up.
    syn: Vec<u8>,
    host_eof: bool,
    host_shut: bool,
}

struct Flow {
    host: i32,
    last: Instant,
}

struct Listener {
    host: i32,
    guest_port: u16,
}

struct Slirp {
    iface: Interface,
    dev: Queues,
    socks: SocketSet<'static>,
    dns: u32,
    guest_mac: [u8; 6],
    now: Instant,
    tcp: BTreeMap<Key, Conn>,
    udp: BTreeMap<Key, Flow>,
    /// ICMP echo flows by the guest's identifier and the address it sends echo requests to.
    icmp: BTreeMap<(u16, u32), Flow>,
    listeners: Vec<Listener>,
    next_port: u16,
}

impl Slirp {
    fn new(dns: u32, seed: u64, now: Instant) -> Slirp {
        let mut dev = Queues::default();
        let mut config = Config::new(HardwareAddress::Ethernet(EthernetAddress(GATEWAY_MAC)));
        config.random_seed = seed;
        let mut iface = Interface::new(config, &mut dev, now);
        iface.update_ip_addrs(|addrs| {
            for a in [GATEWAY, DNS] {
                addrs
                    .push(IpCidr::new(IpAddress::Ipv4(a.into()), 24))
                    .unwrap();
            }
        });
        // Every destination is the stack's to answer: it stands for the whole outside network.
        iface.set_any_ip(true);
        Slirp {
            iface,
            dev,
            socks: SocketSet::new(Vec::new()),
            dns,
            guest_mac: [0xff; 6],
            now,
            tcp: BTreeMap::new(),
            udp: BTreeMap::new(),
            icmp: BTreeMap::new(),
            listeners: Vec::new(),
            next_port: FIRST_EPHEMERAL_PORT,
        }
    }

    /// The host address that a guest-side destination stands for.
    fn host_endpoint(&self, dst: u32, port: u16) -> (u32, u16) {
        match (dst, port) {
            (GATEWAY, _) => (LOOPBACK, port),
            (DNS, 53) => (self.dns, 53),
            _ => (dst, port),
        }
    }

    fn input(&mut self, f: Vec<u8>) {
        if f.len() < 14 {
            return;
        }
        self.guest_mac.copy_from_slice(&f[6..12]);
        match be16(&f[12..]) {
            0x0806 if f.len() >= 42 => {
                // Only the two addresses of the network answer ARP, not the guest's own.
                let target = be32(&f[38..]);
                if target == GATEWAY || target == DNS {
                    self.dev.rx.push_back(f);
                }
            }
            0x0800 if f.len() >= 34 => {
                let ihl = usize::from(f[14] & 0x0f) * 4;
                if f.len() < 14 + ihl + 8 {
                    return;
                }
                let dst = be32(&f[30..]);
                match f[14 + 9] {
                    17 => self.udp_input(&f, 14 + ihl),
                    6 => self.tcp_input(f, 14 + ihl),
                    // The stack answers for the network's own two addresses only.
                    _ if dst == GATEWAY || dst == DNS => self.dev.rx.push_back(f),
                    1 => self.icmp_input(&f, 14 + ihl),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn tcp_input(&mut self, f: Vec<u8>, at: usize) {
        if f.len() < at + 14 {
            return;
        }
        let flags = f[at + 13];
        let (syn, ack) = (flags & 0x02 != 0, flags & 0x10 != 0);
        let key = (be16(&f[at..]), be32(&f[30..]), be16(&f[at + 2..]));
        if syn && !ack {
            match self.tcp.get_mut(&key) {
                Some(c) if c.sock.is_none() => {
                    c.syn = f;
                    return;
                }
                Some(_) => {}
                None => {
                    let (ip, port) = self.host_endpoint(key.1, key.2);
                    let host = unsafe { sock_open(KIND_TCP, ip, i32::from(port)) };
                    if host >= 0 {
                        let conn = Conn {
                            host,
                            sock: None,
                            syn: f,
                            host_eof: false,
                            host_shut: false,
                        };
                        self.tcp.insert(key, conn);
                        return;
                    }
                    // A SYN that no socket takes gets a reset from the stack.
                }
            }
        }
        self.dev.rx.push_back(f);
    }

    fn udp_input(&mut self, f: &[u8], at: usize) {
        let dst = be32(&f[30..]);
        let dport = be16(&f[at + 2..]);
        if dport == 67 {
            if let Some(reply) = dhcp_reply(f, at) {
                self.dev.tx.push_back(reply);
            }
            return;
        }
        if dst == 0xffff_ffff || dst & !NETMASK == !NETMASK {
            return;
        }
        let len = usize::from(be16(&f[at + 4..])).clamp(8, f.len() - at);
        let payload = &f[at + 8..at + len];
        let key = (be16(&f[at..]), dst, dport);
        if !self.udp.contains_key(&key) {
            let (ip, port) = self.host_endpoint(dst, dport);
            let host = unsafe { sock_open(KIND_UDP, ip, i32::from(port)) };
            if host < 0 {
                return;
            }
            self.udp.insert(
                key,
                Flow {
                    host,
                    last: self.now,
                },
            );
        }
        let flow = self.udp.get_mut(&key).unwrap();
        flow.last = self.now;
        unsafe { sock_send(flow.host, payload.as_ptr(), payload.len()) };
    }

    /// Passes a guest's echo request to a host ICMP socket; the stack would answer for anyone.
    fn icmp_input(&mut self, f: &[u8], at: usize) {
        let end = (14 + usize::from(be16(&f[16..]))).min(f.len());
        let msg = &f[at..end.max(at)];
        if msg.len() < 8 || msg[0] != 8 {
            return;
        }
        let key = (be16(&msg[4..]), be32(&f[30..]));
        if !self.icmp.contains_key(&key) {
            let host = unsafe { sock_open(KIND_ICMP, key.1, 0) };
            if host < 0 {
                return;
            }
            self.icmp.insert(
                key,
                Flow {
                    host,
                    last: self.now,
                },
            );
        }
        let flow = self.icmp.get_mut(&key).unwrap();
        flow.last = self.now;
        unsafe { sock_send(flow.host, msg.as_ptr(), msg.len()) };
    }

    fn icmp_poll(&mut self) {
        let mut data = vec![0u8; 65507];
        let mut idle = Vec::new();
        for (key, flow) in self.icmp.iter_mut() {
            loop {
                let n = unsafe { sock_recv(flow.host, data.as_mut_ptr(), data.len()) };
                if n <= 0 {
                    break;
                }
                let msg = &mut data[..n as usize];
                if msg.len() < 8 || msg[0] != 0 {
                    continue;
                }
                flow.last = self.now;
                // The host's socket may have its own identifier; the guest waits for its own.
                msg[4..6].copy_from_slice(&key.0.to_be_bytes());
                msg[2..4].fill(0);
                let sum = ip_checksum(msg);
                msg[2..4].copy_from_slice(&sum.to_be_bytes());
                self.dev
                    .tx
                    .push_back(ip_frame(self.guest_mac, 1, key.1, GUEST, msg));
            }
            if (self.now - flow.last).total_millis() as i64 >= UDP_IDLE_MS {
                idle.push(*key);
            }
        }
        for key in idle {
            let flow = self.icmp.remove(&key).unwrap();
            unsafe { sock_close(flow.host) };
        }
    }

    fn ephemeral_port(&mut self) -> u16 {
        loop {
            let port = self.next_port;
            self.next_port = self
                .next_port
                .checked_add(1)
                .unwrap_or(FIRST_EPHEMERAL_PORT);
            if !self.tcp.keys().any(|k| k.1 == GATEWAY && k.2 == port) {
                return port;
            }
        }
    }

    /// Opens a connection to the guest, from the gateway, for each one the host accepted.
    fn accept_forwarded(&mut self) {
        for i in 0..self.listeners.len() {
            let (listener, guest_port) = (self.listeners[i].host, self.listeners[i].guest_port);
            loop {
                let host = unsafe { sock_accept(listener) };
                if host < 0 {
                    break;
                }
                let port = self.ephemeral_port();
                let mut s = tcp_socket();
                let remote = (IpAddress::Ipv4(GUEST.into()), guest_port);
                let local = (IpAddress::Ipv4(GATEWAY.into()), port);
                if s.connect(self.iface.context(), remote, local).is_err() {
                    unsafe { sock_close(host) };
                    continue;
                }
                let sock = Some(self.socks.add(s));
                let conn = Conn {
                    host,
                    sock,
                    syn: Vec::new(),
                    host_eof: false,
                    host_shut: false,
                };
                self.tcp.insert((guest_port, GATEWAY, port), conn);
            }
        }
    }

    fn poll(&mut self, now: Instant) -> i64 {
        self.now = now;
        self.accept_forwarded();
        self.connect_pending();
        self.iface.poll(now, &mut self.dev, &mut self.socks);
        self.relay();
        self.iface.poll(now, &mut self.dev, &mut self.socks);
        self.udp_poll();
        self.icmp_poll();
        let tcp = self
            .iface
            .poll_delay(now, &self.socks)
            .map(|d| d.total_millis() as i64);
        let udp = (!self.udp.is_empty() || !self.icmp.is_empty()).then_some(UDP_IDLE_MS);
        match (tcp, udp) {
            (Some(a), Some(b)) => a.min(b),
            (a, b) => a.or(b).unwrap_or(-1),
        }
    }

    /// Passes the held SYN on for each connection whose host side has settled.
    fn connect_pending(&mut self) {
        let pending: Vec<Key> = self
            .tcp
            .iter()
            .filter(|(_, c)| c.sock.is_none())
            .map(|(k, _)| *k)
            .collect();
        for key in pending {
            let conn = self.tcp.get_mut(&key).unwrap();
            match unsafe { sock_status(conn.host) } {
                0 => continue,
                1 => {
                    let mut s = tcp_socket();
                    let local = IpListenEndpoint {
                        addr: Some(IpAddress::Ipv4(key.1.into())),
                        port: key.2,
                    };
                    s.listen(local).unwrap();
                    conn.sock = Some(self.socks.add(s));
                    self.dev.rx.push_back(std::mem::take(&mut conn.syn));
                }
                _ => {
                    unsafe { sock_close(conn.host) };
                    let conn = self.tcp.remove(&key).unwrap();
                    self.dev.rx.push_back(conn.syn);
                }
            }
            // Each SYN reaches the stack alone, so it meets the one socket listening for it.
            self.iface.poll(self.now, &mut self.dev, &mut self.socks);
        }
    }

    fn relay(&mut self) {
        let mut dead = Vec::new();
        for (key, c) in self.tcp.iter_mut() {
            let Some(handle) = c.sock else { continue };
            let s = self.socks.get_mut::<tcp::Socket>(handle);
            if matches!(s.state(), tcp::State::Closed | tcp::State::TimeWait) {
                dead.push(*key);
                continue;
            }
            let mut failed = false;
            while s.can_recv() {
                let host = c.host;
                let sent = s.recv(|b| {
                    let n = unsafe { sock_send(host, b.as_ptr(), b.len()) };
                    (n.max(0) as usize, n)
                });
                match sent {
                    Ok(n) if n > 0 => {}
                    Ok(0) => break,
                    _ => {
                        failed = true;
                        break;
                    }
                }
            }
            while !failed && !c.host_eof && s.can_send() {
                let host = c.host;
                let got = s.send(|b| {
                    let n = unsafe { sock_recv(host, b.as_mut_ptr(), b.len()) };
                    (n.max(0) as usize, n)
                });
                match got {
                    Ok(n) if n > 0 => {}
                    Ok(0) => break,
                    Ok(-1) => {
                        c.host_eof = true;
                        s.close();
                    }
                    _ => failed = true,
                }
            }
            if failed {
                s.abort();
                continue;
            }
            let guest_done = matches!(
                s.state(),
                tcp::State::CloseWait | tcp::State::LastAck | tcp::State::Closing
            );
            if guest_done && !c.host_shut && !s.can_recv() {
                unsafe { sock_shutdown(c.host) };
                c.host_shut = true;
            }
        }
        for key in dead {
            let c = self.tcp.remove(&key).unwrap();
            self.socks.remove(c.sock.unwrap());
            unsafe { sock_close(c.host) };
        }
    }

    fn udp_poll(&mut self) {
        let mut data = vec![0u8; 65507];
        let mut idle = Vec::new();
        for (key, flow) in self.udp.iter_mut() {
            loop {
                let n = unsafe { sock_recv(flow.host, data.as_mut_ptr(), data.len()) };
                if n <= 0 {
                    break;
                }
                flow.last = self.now;
                let frame = udp_frame(
                    self.guest_mac,
                    (key.1, key.2),
                    (GUEST, key.0),
                    &data[..n as usize],
                );
                self.dev.tx.push_back(frame);
            }
            if (self.now - flow.last).total_millis() as i64 >= UDP_IDLE_MS {
                idle.push(*key);
            }
        }
        for key in idle {
            let flow = self.udp.remove(&key).unwrap();
            unsafe { sock_close(flow.host) };
        }
    }
}

fn tcp_socket() -> tcp::Socket<'static> {
    let rx = tcp::SocketBuffer::new(vec![0; TCP_BUFFER]);
    let tx = tcp::SocketBuffer::new(vec![0; TCP_BUFFER]);
    let mut s = tcp::Socket::new(rx, tx);
    s.set_nagle_enabled(false);
    s
}

fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// An IPv4 frame from the network to the guest.
fn ip_frame(dst_mac: [u8; 6], proto: u8, src: u32, dst: u32, payload: &[u8]) -> Vec<u8> {
    let mut f = vec![0u8; 34 + payload.len()];
    f[0..6].copy_from_slice(&dst_mac);
    f[6..12].copy_from_slice(&GATEWAY_MAC);
    f[12..14].copy_from_slice(&0x0800u16.to_be_bytes());
    let ip = &mut f[14..34];
    ip[0] = 0x45;
    ip[2..4].copy_from_slice(&((20 + payload.len()) as u16).to_be_bytes());
    ip[8] = 64;
    ip[9] = proto;
    ip[12..16].copy_from_slice(&src.to_be_bytes());
    ip[16..20].copy_from_slice(&dst.to_be_bytes());
    let sum = ip_checksum(ip);
    ip[10..12].copy_from_slice(&sum.to_be_bytes());
    f[34..].copy_from_slice(payload);
    f
}

/// An IPv4 UDP frame from the network to the guest, without a UDP checksum (IPv4 allows that).
fn udp_frame(dst_mac: [u8; 6], src: (u32, u16), dst: (u32, u16), payload: &[u8]) -> Vec<u8> {
    let mut udp = vec![0u8; 8 + payload.len()];
    udp[0..2].copy_from_slice(&src.1.to_be_bytes());
    udp[2..4].copy_from_slice(&dst.1.to_be_bytes());
    udp[4..6].copy_from_slice(&((8 + payload.len()) as u16).to_be_bytes());
    udp[8..].copy_from_slice(payload);
    ip_frame(dst_mac, 17, src.0, dst.0, &udp)
}

/// The Internet checksum; an odd last byte counts as the high byte of a word.
fn ip_checksum(h: &[u8]) -> u16 {
    let mut sum: u32 = h
        .chunks(2)
        .map(|c| u32::from(c[0]) << 8 | u32::from(*c.get(1).unwrap_or(&0)))
        .sum();
    while sum > 0xffff {
        sum = (sum >> 16) + (sum & 0xffff);
    }
    !(sum as u16)
}

/// Answers a DHCP DISCOVER with an OFFER and a REQUEST with an ACK.
/// The lease is the fixed guest address, with the gateway as router and 10.0.2.3 as resolver.
fn dhcp_reply(f: &[u8], at: usize) -> Option<Vec<u8>> {
    let b = f.get(at + 8..)?;
    if b.len() < 240 || b[0] != 1 || be32(&b[236..]) != 0x6382_5363 {
        return None;
    }
    let mut kind = 0;
    let mut o = &b[240..];
    while o.len() >= 2 && o[0] != 255 {
        if o[0] == 0 {
            o = &o[1..];
            continue;
        }
        let len = usize::from(o[1]);
        if o[0] == 53 && len >= 1 && o.len() >= 3 {
            kind = o[2];
        }
        o = o.get(2 + len..)?;
    }
    let reply = match kind {
        1 => 2,
        3 => 5,
        _ => return None,
    };
    let mut p = vec![0u8; 240];
    p[0..3].copy_from_slice(&[2, 1, 6]);
    p[4..8].copy_from_slice(&b[4..8]);
    p[10..12].copy_from_slice(&b[10..12]);
    p[16..20].copy_from_slice(&GUEST.to_be_bytes());
    p[20..24].copy_from_slice(&GATEWAY.to_be_bytes());
    p[28..44].copy_from_slice(&b[28..44]);
    p[236..240].copy_from_slice(&0x6382_5363u32.to_be_bytes());
    p.extend_from_slice(&[53, 1, reply, 54, 4]);
    p.extend_from_slice(&GATEWAY.to_be_bytes());
    p.extend_from_slice(&[51, 4, 0, 1, 0x51, 0x80, 1, 4]);
    p.extend_from_slice(&NETMASK.to_be_bytes());
    p.extend_from_slice(&[3, 4]);
    p.extend_from_slice(&GATEWAY.to_be_bytes());
    p.extend_from_slice(&[6, 4]);
    p.extend_from_slice(&DNS.to_be_bytes());
    p.push(255);
    Some(udp_frame([0xff; 6], (GATEWAY, 67), (0xffff_ffff, 68), &p))
}
