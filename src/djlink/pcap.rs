//! 011-T1.5 — a small pcap / pcapng reader for replay tests.
//!
//! Enough of both formats to replay the DJ Link fixtures in
//! `tests/fixtures/djlink/`: classic pcap (either byte order, µs or ns),
//! pcapng (SHB / IDB / EPB / SPB, `if_tsresol`), link types Ethernet (1,
//! with 802.1Q), BSD loopback (0 / 108) and Apple PKTAP (258, the
//! `tcpdump -i pktap,…` captures), IPv4 with fragment reassembly (NFS
//! reads arrive fragmented), UDP and TCP.
//!
//! Test tooling, not a live path — but still total: a truncated or odd
//! capture is an `Err` or a skipped frame, never a panic.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Udp {
        sport: u16,
        dport: u16,
    },
    Tcp {
        sport: u16,
        dport: u16,
        seq: u32,
        flags: u8,
    },
}

/// One IPv4 datagram (after reassembly) carrying UDP or TCP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Capture timestamp since the Unix epoch.
    pub ts: Duration,
    pub src: Ipv4Addr,
    pub dst: Ipv4Addr,
    pub transport: Transport,
    pub payload: Vec<u8>,
}

impl Frame {
    pub fn udp_dport(&self) -> Option<u16> {
        match self.transport {
            Transport::Udp { dport, .. } => Some(dport),
            _ => None,
        }
    }
}

fn rd_u16(b: &[u8], at: usize, le: bool) -> Option<u16> {
    let s = b.get(at..at + 2)?;
    Some(if le {
        u16::from_le_bytes([s[0], s[1]])
    } else {
        u16::from_be_bytes([s[0], s[1]])
    })
}

fn rd_u32(b: &[u8], at: usize, le: bool) -> Option<u32> {
    let s = b.get(at..at + 4)?;
    Some(if le {
        u32::from_le_bytes([s[0], s[1], s[2], s[3]])
    } else {
        u32::from_be_bytes([s[0], s[1], s[2], s[3]])
    })
}

/// Parse a whole capture file.
pub fn read(bytes: &[u8]) -> Result<Vec<Frame>, String> {
    let magic = rd_u32(bytes, 0, true).ok_or("empty capture")?;
    let mut ip = Reassembler::default();
    let mut out = Vec::new();
    match magic {
        0x0a0d_0d0a => read_pcapng(bytes, &mut ip, &mut out)?,
        0xa1b2_c3d4 | 0xa1b2_3c4d | 0xd4c3_b2a1 | 0x4d3c_b2a1 => {
            read_pcap(bytes, &mut ip, &mut out)?
        }
        other => return Err(format!("not a pcap/pcapng file (magic {other:#010x})")),
    }
    Ok(out)
}

fn read_pcap(b: &[u8], ip: &mut Reassembler, out: &mut Vec<Frame>) -> Result<(), String> {
    let m = rd_u32(b, 0, true).ok_or("short header")?;
    let le = matches!(m, 0xa1b2_c3d4 | 0xa1b2_3c4d);
    let nanos = matches!(m, 0xa1b2_3c4d | 0x4d3c_b2a1);
    let linktype = rd_u32(b, 20, le).ok_or("short header")?;
    let mut at = 24;
    while at + 16 <= b.len() {
        let sec = rd_u32(b, at, le).unwrap_or(0) as u64;
        let frac = rd_u32(b, at + 4, le).unwrap_or(0) as u64;
        let caplen = rd_u32(b, at + 8, le).unwrap_or(0) as usize;
        let data = b.get(at + 16..at + 16 + caplen).ok_or("truncated record")?;
        let ts = Duration::from_secs(sec)
            + if nanos {
                Duration::from_nanos(frac)
            } else {
                Duration::from_micros(frac)
            };
        link(linktype, data, ts, ip, out);
        at += 16 + caplen;
    }
    Ok(())
}

fn read_pcapng(b: &[u8], ip: &mut Reassembler, out: &mut Vec<Frame>) -> Result<(), String> {
    let mut le = true;
    // Per interface: (link type, timestamp units per second).
    let mut ifaces: Vec<(u32, u64)> = Vec::new();
    let mut at = 0usize;
    while at + 12 <= b.len() {
        let btype = rd_u32(b, at, le).ok_or("short block")?;
        if btype == 0x0a0d_0d0a {
            let bom = rd_u32(b, at + 8, true).ok_or("short SHB")?;
            le = bom == 0x1a2b_3c4d;
            ifaces.clear();
        }
        let blen = rd_u32(b, at + 4, le).ok_or("short block")? as usize;
        if blen < 12 || at + blen > b.len() {
            return Err(format!("bad block length {blen} at {at}"));
        }
        let body = &b[at + 8..at + blen - 4];
        match btype {
            0x0000_0001 => {
                let linktype = rd_u16(body, 0, le).unwrap_or(0) as u32;
                let mut units = 1_000_000u64;
                // Options from byte 8: code u16, len u16, value padded to 4.
                let mut o = 8;
                while o + 4 <= body.len() {
                    let code = rd_u16(body, o, le).unwrap_or(0);
                    let len = rd_u16(body, o + 2, le).unwrap_or(0) as usize;
                    if code == 0 {
                        break;
                    }
                    if code == 9 && len >= 1 {
                        if let Some(&v) = body.get(o + 4) {
                            units = if v & 0x80 == 0 {
                                10u64.checked_pow(v as u32).unwrap_or(1_000_000)
                            } else {
                                1u64.checked_shl((v & 0x7f) as u32).unwrap_or(1_000_000)
                            };
                        }
                    }
                    o += 4 + len.div_ceil(4) * 4;
                }
                ifaces.push((linktype, units.max(1)));
            }
            0x0000_0006 => {
                let id = rd_u32(body, 0, le).unwrap_or(0) as usize;
                let hi = rd_u32(body, 4, le).unwrap_or(0) as u64;
                let lo = rd_u32(body, 8, le).unwrap_or(0) as u64;
                let caplen = rd_u32(body, 12, le).unwrap_or(0) as usize;
                let (lt, units) = ifaces.get(id).copied().unwrap_or((1, 1_000_000));
                let t = (hi << 32) | lo;
                let ts = Duration::from_secs(t / units)
                    + Duration::from_nanos(
                        ((t % units) as u128 * 1_000_000_000 / units as u128) as u64,
                    );
                if let Some(data) = body.get(20..20 + caplen) {
                    link(lt, data, ts, ip, out);
                }
            }
            0x0000_0003 => {
                let (lt, _) = ifaces.first().copied().unwrap_or((1, 1_000_000));
                if let Some(data) = body.get(4..) {
                    link(lt, data, Duration::ZERO, ip, out);
                }
            }
            _ => {}
        }
        at += blen;
    }
    Ok(())
}

fn link(linktype: u32, data: &[u8], ts: Duration, ip: &mut Reassembler, out: &mut Vec<Frame>) {
    match linktype {
        1 => ethernet(data, ts, ip, out),
        0 | 108 => {
            if let Some(rest) = data.get(4..) {
                ipv4(rest, ts, ip, out);
            }
        }
        258 => {
            // Apple PKTAP: host-order (little-endian on Apple silicon /
            // x86) header whose first field is its own length and second
            // the DLT of what follows.
            let Some(hlen) = rd_u32(data, 0, true) else {
                return;
            };
            let next = rd_u32(data, 4, true).unwrap_or(1);
            if let Some(rest) = data.get(hlen as usize..) {
                link(next, rest, ts, ip, out);
            }
        }
        _ => {}
    }
}

fn ethernet(data: &[u8], ts: Duration, ip: &mut Reassembler, out: &mut Vec<Frame>) {
    let mut et = rd_u16(data, 12, false).unwrap_or(0);
    let mut off = 14;
    if et == 0x8100 {
        et = rd_u16(data, 16, false).unwrap_or(0);
        off = 18;
    }
    if et == 0x0800 {
        if let Some(rest) = data.get(off..) {
            ipv4(rest, ts, ip, out);
        }
    }
}

/// Fragments of one datagram by offset, and its total length once known.
type Pending = (Vec<(usize, Vec<u8>)>, Option<usize>);

#[derive(Default)]
struct Reassembler {
    /// (src, dst, id, proto) → (fragments by offset, total length once the
    /// last fragment arrived).
    pending: HashMap<(Ipv4Addr, Ipv4Addr, u16, u8), Pending>,
}

fn ipv4(d: &[u8], ts: Duration, re: &mut Reassembler, out: &mut Vec<Frame>) {
    let Some(&vihl) = d.first() else { return };
    if vihl >> 4 != 4 {
        return;
    }
    let ihl = (vihl & 0x0f) as usize * 4;
    let total = rd_u16(d, 2, false).unwrap_or(0) as usize;
    let id = rd_u16(d, 4, false).unwrap_or(0);
    let ff = rd_u16(d, 6, false).unwrap_or(0);
    let more = ff & 0x2000 != 0;
    let frag_off = (ff & 0x1fff) as usize * 8;
    let proto = d.get(9).copied().unwrap_or(0);
    let (Some(s), Some(t)) = (d.get(12..16), d.get(16..20)) else {
        return;
    };
    let src = Ipv4Addr::new(s[0], s[1], s[2], s[3]);
    let dst = Ipv4Addr::new(t[0], t[1], t[2], t[3]);
    let Some(body) = d.get(ihl..total.min(d.len()).max(ihl)) else {
        return;
    };
    let whole: Vec<u8> = if !more && frag_off == 0 {
        body.to_vec()
    } else {
        let key = (src, dst, id, proto);
        let entry = re.pending.entry(key).or_default();
        entry.0.push((frag_off, body.to_vec()));
        if !more {
            entry.1 = Some(frag_off + body.len());
        }
        let Some(len) = entry.1 else { return };
        entry.0.sort_by_key(|(o, _)| *o);
        let mut buf = vec![0u8; len];
        let mut covered = 0usize;
        for (o, part) in &entry.0 {
            if *o > covered {
                return; // a hole: wait for the missing fragment
            }
            let end = (*o + part.len()).min(len);
            if end > *o {
                buf[*o..end].copy_from_slice(&part[..end - *o]);
            }
            covered = covered.max(end);
        }
        if covered < len {
            return;
        }
        re.pending.remove(&key);
        buf
    };
    match proto {
        17 => {
            let (Some(sp), Some(dp)) = (rd_u16(&whole, 0, false), rd_u16(&whole, 2, false)) else {
                return;
            };
            if let Some(p) = whole.get(8..) {
                out.push(Frame {
                    ts,
                    src,
                    dst,
                    transport: Transport::Udp {
                        sport: sp,
                        dport: dp,
                    },
                    payload: p.to_vec(),
                });
            }
        }
        6 => {
            let (Some(sp), Some(dp), Some(seq)) = (
                rd_u16(&whole, 0, false),
                rd_u16(&whole, 2, false),
                rd_u32(&whole, 4, false),
            ) else {
                return;
            };
            let doff = whole.get(12).map(|b| (b >> 4) as usize * 4).unwrap_or(20);
            let flags = whole.get(13).copied().unwrap_or(0);
            if let Some(p) = whole.get(doff..) {
                out.push(Frame {
                    ts,
                    src,
                    dst,
                    transport: Transport::Tcp {
                        sport: sp,
                        dport: dp,
                        seq,
                        flags,
                    },
                    payload: p.to_vec(),
                });
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eth_udp(src: [u8; 4], dst: [u8; 4], dport: u16, payload: &[u8]) -> Vec<u8> {
        let mut f = vec![0u8; 14];
        f[12..14].copy_from_slice(&0x0800u16.to_be_bytes());
        let total = 20 + 8 + payload.len();
        let mut ip = vec![0x45, 0, 0, 0, 0, 1, 0, 0, 64, 17, 0, 0];
        ip[2..4].copy_from_slice(&(total as u16).to_be_bytes());
        ip.extend_from_slice(&src);
        ip.extend_from_slice(&dst);
        let mut udp = vec![0u8; 8];
        udp[0..2].copy_from_slice(&50000u16.to_be_bytes());
        udp[2..4].copy_from_slice(&dport.to_be_bytes());
        f.extend(ip);
        f.extend(udp);
        f.extend_from_slice(payload);
        f
    }

    #[test]
    fn reads_a_minimal_pcap() {
        let frame = eth_udp([169, 254, 0, 2], [169, 254, 255, 255], 50000, b"hello");
        let mut file = Vec::new();
        file.extend_from_slice(&0xa1b2_c3d4u32.to_le_bytes());
        file.extend_from_slice(&[
            2, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0, 0, 1, 0, 0, 0,
        ]);
        file.extend_from_slice(&7u32.to_le_bytes());
        file.extend_from_slice(&500u32.to_le_bytes());
        file.extend_from_slice(&(frame.len() as u32).to_le_bytes());
        file.extend_from_slice(&(frame.len() as u32).to_le_bytes());
        file.extend_from_slice(&frame);
        let frames = read(&file).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].payload, b"hello");
        assert_eq!(frames[0].udp_dport(), Some(50000));
        assert_eq!(frames[0].ts, Duration::from_micros(7_000_500));
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        assert!(read(b"").is_err());
        assert!(read(&[0xa1, 0xb2, 0xc3]).is_err());
        let mut f = 0x0a0d_0d0au32.to_le_bytes().to_vec();
        f.extend_from_slice(&[0xff; 12]);
        assert!(read(&f).is_err());
    }
}
