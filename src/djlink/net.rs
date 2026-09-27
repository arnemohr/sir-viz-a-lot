//! 011-T1.7 — sockets and interfaces for DJ Link.
//!
//! Std `UdpSocket` plus `libc` for the three things std cannot do:
//! `SO_REUSEPORT` (so a restarted rmap can rebind 50000–50002 while the old
//! socket lingers), `IP_BOUND_IF` (pin sends to the DJ network's interface
//! on a Mac with Wi-Fi *and* Ethernet up) and `getifaddrs` (enumerate IPv4
//! interfaces and their MAC, which the keep-alive must carry).
//!
//! Every `unsafe` block is a plain libc call on memory we own; the
//! invariants are stated inline.

use std::io;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};

/// One IPv4 interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Iface {
    pub name: String,
    pub index: u32,
    pub ip: Ipv4Addr,
    pub netmask: Ipv4Addr,
    pub broadcast: Ipv4Addr,
    pub mac: Option<[u8; 6]>,
}

impl Iface {
    /// Is `ip` on this interface's subnet?
    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        let m = u32::from(self.netmask);
        u32::from(self.ip) & m == u32::from(ip) & m
    }

    /// Link-local 169.254/16 — where DJ Link gear lives without DHCP.
    pub fn is_link_local(&self) -> bool {
        self.ip.is_link_local()
    }
}

/// Up, non-loopback IPv4 interfaces with their MAC (when the OS reports
/// one). Empty on failure — the caller treats "no interface" as waiting.
pub fn interfaces() -> Vec<Iface> {
    imp::interfaces()
}

/// Choose the interface to pin (spec 011 Q12): the pref's `pinned` name if
/// given; otherwise the interface whose subnet contains `device_ip` (the
/// first DJ Link device seen), preferring link-local on a tie.
pub fn pick_interface(
    ifaces: &[Iface],
    pinned: Option<&str>,
    device_ip: Option<Ipv4Addr>,
) -> Option<Iface> {
    if let Some(name) = pinned {
        return ifaces.iter().find(|i| i.name == name).cloned();
    }
    let ip = device_ip?;
    let mut hits: Vec<&Iface> = ifaces.iter().filter(|i| i.contains(ip)).collect();
    hits.sort_by_key(|i| !i.is_link_local());
    hits.first().map(|i| (*i).clone())
}

/// Bind a UDP socket on `addr` with `SO_REUSEADDR` + `SO_REUSEPORT` set
/// before `bind`, and broadcast enabled.
pub fn bind_udp(addr: SocketAddrV4) -> io::Result<UdpSocket> {
    let sock = imp::bind_reuse(addr)?;
    sock.set_broadcast(true)?;
    Ok(sock)
}

/// Pin outgoing traffic of `sock` to interface `index` (macOS
/// `IP_BOUND_IF`). A no-op elsewhere.
pub fn bind_to_interface(sock: &UdpSocket, index: u32) -> io::Result<()> {
    imp::bound_if(sock, index)
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd};

    fn last_err<T>() -> io::Result<T> {
        Err(io::Error::last_os_error())
    }

    fn setsockopt_int(
        fd: libc::c_int,
        level: libc::c_int,
        name: libc::c_int,
        v: libc::c_int,
    ) -> io::Result<()> {
        // SAFETY: `v` lives for the call; the length is its exact size.
        let rc = unsafe {
            libc::setsockopt(
                fd,
                level,
                name,
                (&v as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            )
        };
        if rc == 0 { Ok(()) } else { last_err() }
    }

    pub fn bind_reuse(addr: SocketAddrV4) -> io::Result<UdpSocket> {
        // SAFETY: a plain socket(2) call; the fd is owned below.
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0) };
        if fd < 0 {
            return last_err();
        }
        // Own the fd immediately so every early return closes it.
        // SAFETY: `fd` is a fresh, valid, exclusively owned descriptor.
        let sock = unsafe { UdpSocket::from_raw_fd(fd) };
        setsockopt_int(fd, libc::SOL_SOCKET, libc::SO_REUSEADDR, 1)?;
        setsockopt_int(fd, libc::SOL_SOCKET, libc::SO_REUSEPORT, 1)?;
        // SAFETY: zeroed sockaddr_in is a valid bit pattern; we fill it.
        let mut sa: libc::sockaddr_in = unsafe { std::mem::zeroed() };
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
        {
            sa.sin_len = std::mem::size_of::<libc::sockaddr_in>() as u8;
        }
        sa.sin_family = libc::AF_INET as libc::sa_family_t;
        sa.sin_port = addr.port().to_be();
        sa.sin_addr = libc::in_addr {
            s_addr: u32::from(*addr.ip()).to_be(),
        };
        // SAFETY: `sa` is a valid sockaddr_in for the duration of the call.
        let rc = unsafe {
            libc::bind(
                fd,
                (&sa as *const libc::sockaddr_in).cast(),
                std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
            )
        };
        if rc != 0 {
            return last_err();
        }
        Ok(sock)
    }

    #[cfg(target_os = "macos")]
    pub fn bound_if(sock: &UdpSocket, index: u32) -> io::Result<()> {
        setsockopt_int(
            sock.as_raw_fd(),
            libc::IPPROTO_IP,
            libc::IP_BOUND_IF,
            index as libc::c_int,
        )
    }

    #[cfg(not(target_os = "macos"))]
    pub fn bound_if(_sock: &UdpSocket, _index: u32) -> io::Result<()> {
        Ok(())
    }

    fn ipv4_of(sa: *const libc::sockaddr) -> Option<Ipv4Addr> {
        if sa.is_null() {
            return None;
        }
        // SAFETY: non-null sockaddr from getifaddrs; family read first.
        let family = unsafe { (*sa).sa_family } as libc::c_int;
        if family != libc::AF_INET {
            return None;
        }
        // SAFETY: family is AF_INET, so this is a sockaddr_in.
        let sin = unsafe { &*(sa as *const libc::sockaddr_in) };
        Some(Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr)))
    }

    #[cfg(target_os = "macos")]
    fn mac_of(sa: *const libc::sockaddr) -> Option<[u8; 6]> {
        if sa.is_null() {
            return None;
        }
        // SAFETY: non-null sockaddr from getifaddrs; family read first.
        let family = unsafe { (*sa).sa_family } as libc::c_int;
        if family != libc::AF_LINK {
            return None;
        }
        // SAFETY: family is AF_LINK, so this is a sockaddr_dl; sdl_data
        // holds the name (sdl_nlen bytes) followed by the address.
        let dl = unsafe { &*(sa as *const libc::sockaddr_dl) };
        if dl.sdl_alen != 6 {
            return None;
        }
        let data = dl.sdl_data.as_ptr() as *const u8;
        let mut mac = [0u8; 6];
        for (i, b) in mac.iter_mut().enumerate() {
            // SAFETY: getifaddrs allocates sdl_len bytes; nlen + alen fit.
            *b = unsafe { *data.add(dl.sdl_nlen as usize + i) };
        }
        Some(mac)
    }

    #[cfg(not(target_os = "macos"))]
    fn mac_of(_sa: *const libc::sockaddr) -> Option<[u8; 6]> {
        None
    }

    pub fn interfaces() -> Vec<Iface> {
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: getifaddrs writes a list head we free below.
        if unsafe { libc::getifaddrs(&mut head) } != 0 {
            return Vec::new();
        }
        let mut v4: Vec<Iface> = Vec::new();
        let mut macs: Vec<(String, [u8; 6])> = Vec::new();
        let mut cur = head;
        while !cur.is_null() {
            // SAFETY: `cur` walks the list getifaddrs returned.
            let ifa = unsafe { &*cur };
            cur = ifa.ifa_next;
            if ifa.ifa_name.is_null() {
                continue;
            }
            // SAFETY: ifa_name is a NUL-terminated C string.
            let name = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }
                .to_string_lossy()
                .into_owned();
            if let Some(mac) = mac_of(ifa.ifa_addr) {
                macs.push((name.clone(), mac));
                continue;
            }
            let up = ifa.ifa_flags & libc::IFF_UP as libc::c_uint != 0;
            let loopback = ifa.ifa_flags & libc::IFF_LOOPBACK as libc::c_uint != 0;
            let Some(ip) = ipv4_of(ifa.ifa_addr) else {
                continue;
            };
            if !up || loopback {
                continue;
            }
            let netmask = ipv4_of(ifa.ifa_netmask).unwrap_or(Ipv4Addr::new(255, 255, 0, 0));
            let m = u32::from(netmask);
            let broadcast = Ipv4Addr::from(u32::from(ip) & m | !m);
            let cname = std::ffi::CString::new(name.clone()).unwrap_or_default();
            // SAFETY: NUL-terminated name for the call's duration.
            let index = unsafe { libc::if_nametoindex(cname.as_ptr()) };
            v4.push(Iface {
                name,
                index,
                ip,
                netmask,
                broadcast,
                mac: None,
            });
        }
        // SAFETY: frees exactly the list getifaddrs returned.
        unsafe { libc::freeifaddrs(head) };
        for i in &mut v4 {
            i.mac = macs.iter().find(|(n, _)| *n == i.name).map(|(_, m)| *m);
        }
        v4
    }
}

#[cfg(not(unix))]
mod imp {
    use super::*;
    pub fn interfaces() -> Vec<Iface> {
        Vec::new()
    }
    pub fn bind_reuse(addr: SocketAddrV4) -> io::Result<UdpSocket> {
        UdpSocket::bind(addr)
    }
    pub fn bound_if(_sock: &UdpSocket, _index: u32) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iface(name: &str, ip: [u8; 4], mask: [u8; 4]) -> Iface {
        Iface {
            name: name.into(),
            index: 1,
            ip: Ipv4Addr::from(ip),
            netmask: Ipv4Addr::from(mask),
            broadcast: Ipv4Addr::BROADCAST,
            mac: None,
        }
    }

    #[test]
    fn picks_the_subnet_of_the_first_device_and_honours_the_pin() {
        let ifs = vec![
            iface("en0", [192, 168, 1, 20], [255, 255, 255, 0]),
            iface("en5", [169, 254, 7, 7], [255, 255, 0, 0]),
        ];
        let dev = Some(Ipv4Addr::new(169, 254, 1, 2));
        assert_eq!(pick_interface(&ifs, None, dev).unwrap().name, "en5");
        assert_eq!(
            pick_interface(&ifs, None, Some(Ipv4Addr::new(192, 168, 1, 9)))
                .unwrap()
                .name,
            "en0"
        );
        assert_eq!(pick_interface(&ifs, Some("en0"), dev).unwrap().name, "en0");
        assert!(pick_interface(&ifs, None, None).is_none());
        assert!(pick_interface(&ifs, Some("en9"), dev).is_none());
    }

    /// Enumerates without crashing; loopback-only machines return none.
    #[test]
    fn interfaces_enumerate() {
        for i in interfaces() {
            assert!(!i.ip.is_loopback());
        }
    }

    /// Two sockets can share a port (SO_REUSEPORT) on loopback.
    #[test]
    fn reuse_port_allows_rebinding() {
        let a = bind_udp(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = a.local_addr().unwrap().port();
        let b = bind_udp(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port));
        assert!(b.is_ok(), "{b:?}");
    }
}
