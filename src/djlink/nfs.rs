//! 011-T5.1 / T5.2 — a minimal ONC-RPC / NFSv2 client for the players'
//! built-in file servers.
//!
//! Clean-room from RFC 1057 (RPC), RFC 1094 (NFSv2 + MOUNT v1) and the
//! crate-digger notes on Pioneer's variant (`src/main/rpc/{mount,nfs}.x`,
//! offered under MPL-2.0): paths are **UTF-16LE** opaque bytes (not ASCII
//! strings), the players cannot resolve multi-element paths so every
//! element is a separate `LOOKUP`, and USB is exported as `/C/`, SD as
//! `/B/`. UDP only, `AUTH_NONE`, retransmit with a growing timeout.
//!
//! Four procedures are enough: portmap `GETPORT`, mount `MNT`, NFS
//! `LOOKUP` and `READ`. The client blocks; it runs on the metadata worker.

use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::time::Duration;

pub const PORTMAP_PROG: u32 = 100_000;
pub const PORTMAP_VERS: u32 = 2;
pub const PORTMAP_PORT: u16 = 111;
pub const MOUNT_PROG: u32 = 100_005;
pub const MOUNT_VERS: u32 = 1;
pub const NFS_PROG: u32 = 100_003;
pub const NFS_VERS: u32 = 2;
pub const PROC_GETPORT: u32 = 3;
pub const PROC_MNT: u32 = 1;
pub const PROC_LOOKUP: u32 = 4;
pub const PROC_READ: u32 = 6;
/// NFSv2 file handles are 32 opaque bytes.
pub const FHSIZE: usize = 32;
/// Read chunk (crate-digger's default; the NFSv2 maximum is 8192).
pub const READ_SIZE: u32 = 2048;
/// Refuse files larger than this (an `export.pdb` is a few MB).
pub const MAX_FILE: u32 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NfsError {
    Io(String),
    /// RPC-level refusal or garbage.
    Rpc(String),
    /// NFS / mount status other than OK (`NFSERR_ACCES` on mount = empty
    /// slot).
    Status(u32),
    Timeout,
}

impl std::fmt::Display for NfsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NfsError::Io(e) => write!(f, "NFS I/O: {e}"),
            NfsError::Rpc(e) => write!(f, "RPC: {e}"),
            NfsError::Status(s) => write!(f, "NFS status {s}"),
            NfsError::Timeout => write!(f, "NFS timeout"),
        }
    }
}

impl From<std::io::Error> for NfsError {
    fn from(e: std::io::Error) -> Self {
        NfsError::Io(e.to_string())
    }
}

/// XDR writer.
#[derive(Default)]
pub struct Xdr(pub Vec<u8>);

impl Xdr {
    pub fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    /// Variable-length opaque: length, bytes, zero pad to 4.
    pub fn opaque(&mut self, b: &[u8]) -> &mut Self {
        self.u32(b.len() as u32);
        self.fixed(b)
    }
    /// Fixed-length opaque: bytes, zero pad to 4.
    pub fn fixed(&mut self, b: &[u8]) -> &mut Self {
        self.0.extend_from_slice(b);
        self.0.resize(self.0.len() + (4 - b.len() % 4) % 4, 0);
        self
    }
}

/// XDR reader (checked).
pub struct XdrRead<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> XdrRead<'a> {
    pub fn new(b: &'a [u8]) -> Self {
        Self { b, at: 0 }
    }
    pub fn u32(&mut self) -> Result<u32, NfsError> {
        let s = self
            .b
            .get(self.at..self.at + 4)
            .ok_or_else(|| NfsError::Rpc("short reply".into()))?;
        self.at += 4;
        Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    }
    pub fn fixed(&mut self, n: usize) -> Result<&'a [u8], NfsError> {
        let s = self
            .b
            .get(self.at..self.at + n)
            .ok_or_else(|| NfsError::Rpc("short reply".into()))?;
        self.at += n + (4 - n % 4) % 4;
        Ok(s)
    }
    pub fn opaque(&mut self) -> Result<&'a [u8], NfsError> {
        let n = self.u32()? as usize;
        if n > 1 << 20 {
            return Err(NfsError::Rpc(format!("opaque of {n} bytes")));
        }
        self.fixed(n)
    }
}

/// An RPC call message with `AUTH_NONE` credentials.
pub fn rpc_call(xid: u32, prog: u32, vers: u32, proc_: u32, args: &[u8]) -> Vec<u8> {
    let mut x = Xdr::default();
    x.u32(xid).u32(0).u32(2).u32(prog).u32(vers).u32(proc_);
    x.u32(0).u32(0); // cred: AUTH_NONE, empty
    x.u32(0).u32(0); // verf: AUTH_NONE, empty
    x.0.extend_from_slice(args);
    x.0
}

/// Parse an RPC reply: `(xid, result bytes)` when accepted and successful.
pub fn rpc_reply(b: &[u8]) -> Result<(u32, &[u8]), NfsError> {
    let mut r = XdrRead::new(b);
    let xid = r.u32()?;
    if r.u32()? != 1 {
        return Err(NfsError::Rpc("not a reply".into()));
    }
    if r.u32()? != 0 {
        return Err(NfsError::Rpc("reply denied".into()));
    }
    let _flavor = r.u32()?;
    let _verf = r.opaque()?;
    let accept = r.u32()?;
    if accept != 0 {
        return Err(NfsError::Rpc(format!("accept_stat {accept}")));
    }
    Ok((xid, &b[r.at..]))
}

/// Pioneer path encoding: UTF-16LE, no terminator.
pub fn utf16le(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}

/// Parse a `READ` reply body (after the RPC header): `(file size, data)`.
pub fn read_reply(body: &[u8]) -> Result<(u32, &[u8]), NfsError> {
    let mut r = XdrRead::new(body);
    let status = r.u32()?;
    if status != 0 {
        return Err(NfsError::Status(status));
    }
    // fattr: type, mode, nlink, uid, gid, size, … (17 words).
    let mut attrs = [0u32; 17];
    for a in &mut attrs {
        *a = r.u32()?;
    }
    let data = r.opaque()?;
    Ok((attrs[5], data))
}

/// A UDP RPC endpoint on one player.
pub struct Client {
    sock: UdpSocket,
    ip: Ipv4Addr,
    xid: u32,
    timeout: Duration,
}

impl Client {
    pub fn new(ip: Ipv4Addr, timeout: Duration) -> Result<Self, NfsError> {
        let sock = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0))?;
        Ok(Self {
            sock,
            ip,
            xid: std::process::id().wrapping_mul(2654435761),
            timeout,
        })
    }

    /// One call with retransmits (250 ms, doubling, up to `timeout` total).
    pub fn call(
        &mut self,
        port: u16,
        prog: u32,
        vers: u32,
        proc_: u32,
        args: &[u8],
    ) -> Result<Vec<u8>, NfsError> {
        self.xid = self.xid.wrapping_add(1);
        let msg = rpc_call(self.xid, prog, vers, proc_, args);
        let dest = SocketAddrV4::new(self.ip, port);
        let mut wait = Duration::from_millis(250);
        let deadline = std::time::Instant::now() + self.timeout;
        let mut buf = vec![0u8; 16 * 1024];
        while std::time::Instant::now() < deadline {
            self.sock.send_to(&msg, dest)?;
            self.sock.set_read_timeout(Some(wait))?;
            loop {
                match self.sock.recv_from(&mut buf) {
                    Ok((n, _)) => match rpc_reply(&buf[..n]) {
                        Ok((xid, body)) if xid == self.xid => return Ok(body.to_vec()),
                        Ok(_) => continue, // a late reply to an earlier call
                        Err(e) => return Err(e),
                    },
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        break;
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            wait = (wait * 2).min(Duration::from_secs(2));
        }
        Err(NfsError::Timeout)
    }

    /// Portmap `GETPORT` for (`prog`, `vers`, UDP).
    pub fn getport(&mut self, prog: u32, vers: u32) -> Result<u16, NfsError> {
        let mut a = Xdr::default();
        a.u32(prog).u32(vers).u32(17).u32(0);
        let r = self.call(PORTMAP_PORT, PORTMAP_PROG, PORTMAP_VERS, PROC_GETPORT, &a.0)?;
        let port = XdrRead::new(&r).u32()?;
        if port == 0 || port > u16::MAX as u32 {
            return Err(NfsError::Rpc(format!("program {prog} not registered")));
        }
        Ok(port as u16)
    }

    /// `MNT` a slot export (`/C/` USB, `/B/` SD); returns the root handle.
    pub fn mount(&mut self, mount_port: u16, export: &str) -> Result<[u8; FHSIZE], NfsError> {
        let mut a = Xdr::default();
        a.opaque(&utf16le(export));
        let r = self.call(mount_port, MOUNT_PROG, MOUNT_VERS, PROC_MNT, &a.0)?;
        let mut x = XdrRead::new(&r);
        let status = x.u32()?;
        if status != 0 {
            return Err(NfsError::Status(status));
        }
        let mut fh = [0u8; FHSIZE];
        fh.copy_from_slice(x.fixed(FHSIZE)?);
        Ok(fh)
    }

    /// `LOOKUP` one path element in `dir`: `(handle, size)`.
    pub fn lookup(
        &mut self,
        nfs_port: u16,
        dir: &[u8; FHSIZE],
        name: &str,
    ) -> Result<([u8; FHSIZE], u32), NfsError> {
        let mut a = Xdr::default();
        a.fixed(dir).opaque(&utf16le(name));
        let r = self.call(nfs_port, NFS_PROG, NFS_VERS, PROC_LOOKUP, &a.0)?;
        let mut x = XdrRead::new(&r);
        let status = x.u32()?;
        if status != 0 {
            return Err(NfsError::Status(status));
        }
        let mut fh = [0u8; FHSIZE];
        fh.copy_from_slice(x.fixed(FHSIZE)?);
        let mut attrs = [0u32; 17];
        for v in &mut attrs {
            *v = x.u32()?;
        }
        Ok((fh, attrs[5]))
    }

    /// Resolve `path` (`/`-separated, relative to the export) element by
    /// element, then `READ` the whole file.
    pub fn fetch(
        &mut self,
        nfs_port: u16,
        root: &[u8; FHSIZE],
        path: &str,
    ) -> Result<Vec<u8>, NfsError> {
        let mut fh = *root;
        let mut size = 0;
        for el in path.split('/').filter(|e| !e.is_empty()) {
            let (h, s) = self.lookup(nfs_port, &fh, el)?;
            fh = h;
            size = s;
        }
        if size > MAX_FILE {
            return Err(NfsError::Rpc(format!("file of {size} bytes")));
        }
        let mut out = Vec::with_capacity(size as usize);
        while (out.len() as u32) < size {
            let mut a = Xdr::default();
            let want = READ_SIZE.min(size - out.len() as u32);
            a.fixed(&fh).u32(out.len() as u32).u32(want).u32(want);
            let r = self.call(nfs_port, NFS_PROG, NFS_VERS, PROC_READ, &a.0)?;
            let (_, data) = read_reply(&r)?;
            if data.is_empty() {
                break;
            }
            out.extend_from_slice(data);
        }
        Ok(out)
    }
}

/// 011-T5.2 — fetch one file from a player's media slot over NFS:
/// portmap → mount (`/C/` USB, `/B/` SD) → lookup chain → read. HFS+ sticks
/// hide the folder as `.PIONEER`, so a miss on `PIONEER/…` retries with it.
pub fn fetch_file(
    ip: Ipv4Addr,
    sd: bool,
    path: &str,
    timeout: Duration,
) -> Result<Vec<u8>, NfsError> {
    let mut c = Client::new(ip, timeout)?;
    let mount_port = c.getport(MOUNT_PROG, MOUNT_VERS)?;
    let nfs_port = c.getport(NFS_PROG, NFS_VERS)?;
    let root = c.mount(mount_port, if sd { "/B/" } else { "/C/" })?;
    match c.fetch(nfs_port, &root, path) {
        Err(NfsError::Status(_)) if path.starts_with("PIONEER/") => {
            c.fetch(nfs_port, &root, &format!(".{path}"))
        }
        r => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdr_pads_and_reads_back() {
        let mut x = Xdr::default();
        x.u32(7).opaque(b"abcde").fixed(&[1, 2, 3]);
        assert_eq!(x.0.len(), 4 + 4 + 8 + 4);
        let mut r = XdrRead::new(&x.0);
        assert_eq!(r.u32().unwrap(), 7);
        assert_eq!(r.opaque().unwrap(), b"abcde");
        assert_eq!(r.fixed(3).unwrap(), &[1, 2, 3]);
        assert!(r.u32().is_err());
    }

    #[test]
    fn paths_are_utf16le() {
        assert_eq!(utf16le("/C/"), vec![b'/', 0, b'C', 0, b'/', 0]);
    }

    #[test]
    fn rpc_call_and_reply_shapes() {
        let c = rpc_call(9, NFS_PROG, NFS_VERS, PROC_READ, &[0, 0, 0, 1]);
        assert_eq!(&c[..4], &9u32.to_be_bytes());
        assert_eq!(&c[12..16], &NFS_PROG.to_be_bytes());
        let mut r = Xdr::default();
        r.u32(9).u32(1).u32(0).u32(0).opaque(&[]).u32(0).u32(0xdead);
        let (xid, body) = rpc_reply(&r.0).unwrap();
        assert_eq!((xid, body), (9, &0xdeadu32.to_be_bytes()[..]));
        let mut denied = Xdr::default();
        denied.u32(9).u32(1).u32(1);
        assert!(rpc_reply(&denied.0).is_err());
        assert!(rpc_reply(&[1, 2]).is_err());
    }

    /// A fake player on loopback: portmap, mount and NFS on one socket
    /// (dispatch by program number), serving one small file.
    #[test]
    fn fetch_over_a_fake_player() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let file: Vec<u8> = (0..5000u32).map(|i| (i % 251) as u8).collect();
        let f2 = file.clone();
        let t = std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            let mut served = 0;
            while served < 64 {
                let (n, from) = server.recv_from(&mut buf).unwrap();
                let mut r = XdrRead::new(&buf[..n]);
                let xid = r.u32().unwrap();
                let _ = (r.u32(), r.u32());
                let prog = r.u32().unwrap();
                let _vers = r.u32().unwrap();
                let proc_ = r.u32().unwrap();
                let _ = (r.u32(), r.opaque(), r.u32(), r.opaque());
                let mut out = Xdr::default();
                out.u32(xid).u32(1).u32(0).u32(0).opaque(&[]).u32(0);
                match (prog, proc_) {
                    (PORTMAP_PROG, PROC_GETPORT) => {
                        out.u32(port as u32);
                    }
                    (MOUNT_PROG, PROC_MNT) => {
                        assert_eq!(r.opaque().unwrap(), utf16le("/C/").as_slice());
                        out.u32(0).fixed(&[7u8; FHSIZE]);
                    }
                    (NFS_PROG, PROC_LOOKUP) => {
                        let _dir = r.fixed(FHSIZE).unwrap();
                        let name = r.opaque().unwrap().to_vec();
                        if name == utf16le("PIONEER") {
                            out.u32(2); // NFSERR_NOENT: force the .PIONEER retry
                        } else {
                            out.u32(0).fixed(&[8u8; FHSIZE]);
                            for i in 0..17 {
                                out.u32(if i == 5 { 5000 } else { 0 });
                            }
                        }
                    }
                    (NFS_PROG, PROC_READ) => {
                        let _fh = r.fixed(FHSIZE).unwrap();
                        let off = r.u32().unwrap() as usize;
                        let cnt = r.u32().unwrap() as usize;
                        out.u32(0);
                        for i in 0..17 {
                            out.u32(if i == 5 { 5000 } else { 0 });
                        }
                        out.opaque(&f2[off..(off + cnt).min(f2.len())]);
                    }
                    _ => panic!("unexpected {prog} {proc_}"),
                }
                server.send_to(&out.0, from).unwrap();
                served += 1;
                if proc_ == PROC_READ && prog == NFS_PROG {
                    // done once the last chunk was served
                    let off = XdrRead::new(&buf[..n]).at;
                    let _ = off;
                }
            }
        });
        // The fake answers portmap on its own port, so drive the client's
        // steps directly rather than via `fetch_file` (fixed port 111).
        let mut c = Client::new(Ipv4Addr::LOCALHOST, Duration::from_secs(2)).unwrap();
        let root = c.mount(port, "/C/").unwrap();
        let got = match c.fetch(port, &root, "PIONEER/rekordbox/export.pdb") {
            Err(NfsError::Status(2)) => c
                .fetch(port, &root, ".PIONEER/rekordbox/export.pdb")
                .unwrap(),
            other => other.unwrap(),
        };
        assert_eq!(got, file);
        drop(t);
    }
}
