//! 011-T1.7 / T1.8 / T2.3 / T2.4 — the running DJ Link input.
//!
//! Threads (all stop within ~250 ms of `Drop` and are joined there):
//!
//! | thread | job |
//! |---|---|
//! | `rmap-djl-50000` | keep-alive / claim receive → frame queue + announcer |
//! | `rmap-djl-50001` | beat / on-air receive → frame queue |
//! | `rmap-djl-50002` | status receive (unicast to us) → frame queue |
//! | `rmap-djl-announce` | interface pick, virtual-player claim, keep-alives |
//!
//! Receive threads stamp `Instant::now()` right after `recv_from` returns
//! and `try_send` into a bounded queue (dropped + counted when full): the
//! frame thread never blocks. [`DjLink::poll`] drains the queue into the
//! pure [`DjLinkState`] on the frame thread; [`DjLink::lock_update`] then
//! turns this frame's beats into clock corrections (spec 011 §6.2 step 2).
//!
//! **The frame thread must not own the join.** Dropping a `DjLink` joins up
//! to four threads × 250 ms; the app drops it on a helper thread.

use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};

use super::clock_lock::{BeatSample, ClockCorrection, ClockLock};
use super::net::{self, Iface};
use super::packet::{self, Packet};
use super::state::{DjEvent, DjLinkState, Received};
use super::vcdj::{NumberChoice, Outgoing, Vcdj};

/// Receive timeout, so threads notice the stop flag.
const RECV_TIMEOUT: Duration = Duration::from_millis(250);
/// Announcer loop period.
const ANNOUNCE_STEP: Duration = Duration::from_millis(20);
/// Frame queue depth: ~4 decks × (5 status + 2 beats) per second is tiny;
/// this absorbs a stalled frame thread for many seconds.
const QUEUE: usize = 2048;

/// UDP ports. The live protocol uses 50000/50001/50002; tests bind `0`
/// (ephemeral) and read the real ports back from [`DjLink::ports`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ports {
    pub announce: u16,
    pub beat: u16,
    pub status: u16,
}

impl Default for Ports {
    fn default() -> Self {
        Self {
            announce: packet::PORT_ANNOUNCE,
            beat: packet::PORT_BEAT,
            status: packet::PORT_STATUS,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DjLinkConfig {
    /// Pin this interface (BSD name) instead of auto-picking (Q12).
    pub interface: Option<String>,
    pub number: NumberChoice,
    /// Follow this deck instead of the tempo master.
    pub follow_deck: Option<u8>,
    /// Run the virtual player (keep-alives). Without it only broadcast
    /// traffic (discovery, beats) arrives — status is unicast to announced
    /// peers only.
    pub announce: bool,
    pub ports: Ports,
    /// Address the receive sockets bind (`0.0.0.0` live).
    pub bind_ip: Ipv4Addr,
    /// Tests: treat this as the interface and send "broadcasts" to it.
    pub loopback: Option<Ipv4Addr>,
}

impl Default for DjLinkConfig {
    fn default() -> Self {
        Self {
            interface: None,
            number: NumberChoice::Auto,
            follow_deck: None,
            announce: true,
            ports: Ports::default(),
            bind_ip: Ipv4Addr::UNSPECIFIED,
            loopback: None,
        }
    }
}

/// Diagnostics shared by the threads.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DjLinkStatus {
    pub interface: Option<String>,
    pub ip: Option<Ipv4Addr>,
    /// Virtual-player phase label ("player 4", "claiming 7", …).
    pub phase: String,
    pub own_number: Option<u8>,
    pub received: u64,
    pub dropped: u64,
    pub parse_errors: u64,
}

#[derive(Default)]
struct Shared {
    status: Mutex<DjLinkStatus>,
    received: AtomicU64,
    dropped: AtomicU64,
    parse_errors: AtomicU64,
}

/// 011-T1.10 — a copyable snapshot for the UI (Diagnostics, decks).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    pub status: DjLinkStatus,
    /// `(number, name, ip)` of every device on the network.
    pub devices: Vec<(u8, String, Ipv4Addr)>,
    pub decks: Vec<DeckSummary>,
    pub master: Option<u8>,
    /// The deck the clock is locked to (only while DJ Link is the source).
    pub locked_to: Option<u8>,
    /// RMS phase error of the lock, in ms.
    pub lock_rms_ms: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeckSummary {
    pub number: u8,
    pub bpm: Option<f64>,
    pub playing: bool,
    pub master: bool,
    pub on_air: bool,
    pub beat_in_bar: u8,
    pub track: Option<super::state::TrackRef>,
    pub firmware: String,
}

pub struct DjLink {
    rx: Receiver<Received>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    shared: Arc<Shared>,
    ports: Ports,
    state: DjLinkState,
    lock: ClockLock,
    events: Vec<DjEvent>,
    follow_deck: Option<u8>,
}

impl DjLink {
    /// Bind the three ports and start the threads. Fails only if a port
    /// cannot be bound (another app — e.g. rekordbox — holds it without
    /// `SO_REUSEPORT`); the caller logs and continues without DJ Link.
    pub fn start(cfg: DjLinkConfig) -> std::io::Result<Self> {
        let bind = |port| net::bind_udp(SocketAddrV4::new(cfg.bind_ip, port));
        let s_ann = bind(cfg.ports.announce)?;
        let s_beat = bind(cfg.ports.beat)?;
        let s_status = bind(cfg.ports.status)?;
        let port_of = |s: &UdpSocket| s.local_addr().map(|a| a.port());
        let ports = Ports {
            announce: port_of(&s_ann)?,
            beat: port_of(&s_beat)?,
            status: port_of(&s_status)?,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Shared::default());
        let (tx, rx) = bounded::<Received>(QUEUE);
        let (ann_tx, ann_rx) = bounded::<Received>(256);

        let mut threads = Vec::new();
        for (sock, logical, name, fwd) in [
            (s_ann, packet::PORT_ANNOUNCE, "rmap-djl-50000", Some(ann_tx)),
            (s_beat, packet::PORT_BEAT, "rmap-djl-50001", None),
            (s_status, packet::PORT_STATUS, "rmap-djl-50002", None),
        ] {
            sock.set_read_timeout(Some(RECV_TIMEOUT))?;
            let (tx, stop, shared) = (tx.clone(), stop.clone(), shared.clone());
            let fwd = if cfg.announce { fwd } else { None };
            threads.push(
                std::thread::Builder::new()
                    .name(name.into())
                    .spawn(move || recv_loop(sock, logical, tx, fwd, stop, shared))?,
            );
        }
        if cfg.announce {
            let (stop, shared) = (stop.clone(), shared.clone());
            let cfg2 = cfg.clone();
            threads.push(
                std::thread::Builder::new()
                    .name("rmap-djl-announce".into())
                    .spawn(move || announce_loop(cfg2, ports, ann_rx, stop, shared))?,
            );
        }
        tracing::info!(?ports, announce = cfg.announce, "DJ Link started");
        Ok(Self {
            rx,
            stop,
            threads,
            shared,
            ports,
            state: DjLinkState::new(),
            lock: ClockLock::new(),
            events: Vec::new(),
            follow_deck: cfg.follow_deck,
        })
    }

    /// The ports actually bound.
    pub fn ports(&self) -> Ports {
        self.ports
    }

    /// Drain everything received since the last call into the state
    /// machine (non-blocking) and return this frame's events.
    pub fn poll(&mut self, now: Instant) -> &[DjEvent] {
        self.events.clear();
        if let Ok(st) = self.shared.status.lock() {
            self.state.own = st.own_number.zip(st.ip);
        }
        while let Ok(r) = self.rx.try_recv() {
            self.state.apply(&r, &mut self.events);
        }
        self.state.expire(now, &mut self.events);
        &self.events
    }

    /// This frame's clock corrections from the followed deck. `beats_at`
    /// must read the clock **before** any correction is applied.
    pub fn lock_update(
        &mut self,
        now: Instant,
        clock_bpm: f32,
        beats_at: impl Fn(Instant) -> f64,
    ) -> Vec<ClockCorrection> {
        let beats: Vec<BeatSample> = self
            .events
            .iter()
            .filter_map(|e| match *e {
                DjEvent::Beat {
                    player,
                    beat_in_bar,
                    rx,
                    ..
                } => Some(BeatSample {
                    player,
                    beat_in_bar,
                    rx,
                }),
                _ => None,
            })
            .collect();
        let deck = self
            .state
            .follow_deck(self.follow_deck, now, super::clock_lock::SILENCE)
            .filter(|d| d.playing)
            .cloned();
        self.lock
            .update(now, deck.as_ref(), &beats, clock_bpm, beats_at)
    }

    /// The source was deselected: drop the lock so re-selecting re-locks.
    pub fn reset_lock(&mut self) {
        self.lock.reset();
    }

    pub fn follow_deck(&self) -> Option<u8> {
        self.follow_deck
    }

    pub fn set_follow_deck(&mut self, deck: Option<u8>) {
        self.follow_deck = deck;
        self.lock.reset();
    }

    pub fn state(&self) -> &DjLinkState {
        &self.state
    }

    pub fn clock_lock(&self) -> &ClockLock {
        &self.lock
    }

    pub fn summary(&self) -> Summary {
        let bpm = self
            .state
            .master
            .and_then(|m| self.state.decks.get(&m))
            .and_then(|d| d.bpm)
            .unwrap_or(120.0);
        Summary {
            status: self.status(),
            devices: self
                .state
                .devices
                .values()
                .map(|d| (d.number, d.name.clone(), d.ip))
                .collect(),
            decks: self
                .state
                .decks
                .values()
                .filter(|d| d.last_status.is_some() || d.last_beat.is_some())
                .map(|d| DeckSummary {
                    number: d.number,
                    bpm: d.bpm,
                    playing: d.playing,
                    master: d.master,
                    on_air: d.on_air,
                    beat_in_bar: d.beat_in_bar,
                    track: d.track,
                    firmware: d.firmware.clone(),
                })
                .collect(),
            master: self.state.master,
            locked_to: self.lock.locked_deck(),
            lock_rms_ms: self.lock.stats.rms_error_beats * 60_000.0 / bpm.max(1.0),
        }
    }

    /// 011-T3.1 — this frame's values for `Modulator::DjLink`.
    pub fn modulator_values(&self) -> crate::modulators::djlink::DjLinkValues {
        let master = self.state.master.and_then(|m| self.state.decks.get(&m));
        crate::modulators::djlink::DjLinkValues {
            master: self.state.master,
            master_bpm: master.and_then(|d| d.bpm).unwrap_or(0.0) as f32,
            master_pitch_pct: master
                .map(|d| ((d.pitch - 1.0) * 100.0) as f32)
                .unwrap_or(0.0),
            beat_in_bar: master.map(|d| d.beat_in_bar).unwrap_or(0),
            decks: self
                .state
                .decks
                .values()
                .map(|d| crate::modulators::djlink::DeckVals {
                    number: d.number,
                    playing: d.playing,
                    on_air: d.on_air,
                })
                .collect(),
        }
    }

    pub fn status(&self) -> DjLinkStatus {
        let mut st = self
            .shared
            .status
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        st.received = self.shared.received.load(Ordering::Relaxed);
        st.dropped = self.shared.dropped.load(Ordering::Relaxed);
        st.parse_errors = self.shared.parse_errors.load(Ordering::Relaxed);
        st
    }
}

impl Drop for DjLink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        tracing::info!("DJ Link stopped");
    }
}

fn recv_loop(
    sock: UdpSocket,
    logical_port: u16,
    tx: Sender<Received>,
    fwd: Option<Sender<Received>>,
    stop: Arc<AtomicBool>,
    shared: Arc<Shared>,
) {
    let mut buf = [0u8; 2048];
    let mut warned_full = false;
    while !stop.load(Ordering::Relaxed) {
        let (n, from) = match sock.recv_from(&mut buf) {
            Ok(v) => v,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(e) => {
                tracing::debug!(%e, port = logical_port, "DJ Link recv error");
                std::thread::sleep(RECV_TIMEOUT);
                continue;
            }
        };
        let rx = Instant::now();
        let std::net::SocketAddr::V4(from) = from else {
            continue;
        };
        let packet = match packet::parse(logical_port, &buf[..n]) {
            Ok(p) => p,
            Err(_) => {
                shared.parse_errors.fetch_add(1, Ordering::Relaxed);
                continue;
            }
        };
        shared.received.fetch_add(1, Ordering::Relaxed);
        let r = Received {
            rx,
            port: logical_port,
            from: *from.ip(),
            packet,
        };
        if let Some(fwd) = &fwd {
            let _ = fwd.try_send(r.clone());
        }
        match tx.try_send(r) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                shared.dropped.fetch_add(1, Ordering::Relaxed);
                if !warned_full {
                    warned_full = true;
                    tracing::warn!(port = logical_port, "DJ Link queue full; dropping packets");
                }
            }
            Err(TrySendError::Disconnected(_)) => return,
        }
    }
}

/// A MAC for the keep-alive when the OS reports none: a locally
/// administered address derived from the IP (stable per interface).
fn fallback_mac(ip: Ipv4Addr) -> [u8; 6] {
    let o = ip.octets();
    [0x02, 0x72, o[0], o[1], o[2], o[3]]
}

fn announce_loop(
    cfg: DjLinkConfig,
    ports: Ports,
    rx: Receiver<Received>,
    stop: Arc<AtomicBool>,
    shared: Arc<Shared>,
) {
    let mut iface: Option<Iface> = None;
    let mut sock: Option<UdpSocket> = None;
    let mut vcdj: Option<Vcdj> = None;
    // Announcements seen before the interface is known, replayed into the
    // virtual player once it exists (it must know who holds what).
    let mut early: Vec<Received> = Vec::new();
    let mut last_phase = String::new();
    let publish = |iface: &Option<Iface>, v: &Option<Vcdj>| {
        if let Ok(mut st) = shared.status.lock() {
            st.interface = iface.as_ref().map(|i| i.name.clone());
            st.ip = iface.as_ref().map(|i| i.ip);
            st.phase = v
                .as_ref()
                .map(|v| v.phase.label())
                .unwrap_or_else(|| "waiting for devices".into());
            st.own_number = v.as_ref().and_then(|v| v.number());
        }
    };
    publish(&iface, &vcdj);
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        let mut out: Vec<Outgoing> = Vec::new();
        while let Ok(r) = rx.try_recv() {
            match vcdj.as_mut() {
                Some(v) => out.extend(v.observe(r.rx, r.from, &r.packet)),
                None => {
                    if early.len() < 256 {
                        early.push(r);
                    }
                }
            }
        }
        if iface.is_none() {
            let first_device = early.iter().find_map(|r| match &r.packet {
                Packet::KeepAlive(k) => Some(k.ip),
                _ => None,
            });
            let picked = match cfg.loopback {
                Some(ip) => Some(Iface {
                    name: "lo0".into(),
                    index: 0,
                    ip,
                    netmask: Ipv4Addr::new(255, 0, 0, 0),
                    broadcast: ip,
                    mac: None,
                }),
                None => {
                    net::pick_interface(&net::interfaces(), cfg.interface.as_deref(), first_device)
                }
            };
            if let Some(i) = picked {
                match open_send_socket(&i, cfg.loopback.is_some()) {
                    Ok(s) => {
                        tracing::info!(interface = %i.name, ip = %i.ip, "DJ Link interface pinned");
                        let mut v = Vcdj::new(
                            packet::RMAP_DEVICE_NAME,
                            cfg.number,
                            i.ip,
                            i.mac.unwrap_or_else(|| fallback_mac(i.ip)),
                        );
                        for r in early.drain(..) {
                            out.extend(v.observe(r.rx, r.from, &r.packet));
                        }
                        sock = Some(s);
                        vcdj = Some(v);
                        iface = Some(i);
                    }
                    Err(e) => tracing::warn!(%e, "DJ Link: cannot open send socket"),
                }
            }
        }
        if let Some(v) = vcdj.as_mut() {
            out.extend(v.tick(now));
        }
        if let (Some(s), Some(i)) = (&sock, &iface) {
            for o in out {
                let (to, bytes) = match o {
                    Outgoing::Broadcast(b) => (i.broadcast, b),
                    Outgoing::Unicast(ip, b) => (ip, b),
                };
                if let Err(e) = s.send_to(&bytes, SocketAddrV4::new(to, ports.announce)) {
                    tracing::debug!(%e, "DJ Link send failed");
                }
            }
        }
        let phase = vcdj.as_ref().map(|v| v.phase.label()).unwrap_or_default();
        if phase != last_phase {
            tracing::info!(%phase, "DJ Link virtual player");
            last_phase = phase;
            publish(&iface, &vcdj);
        }
        std::thread::sleep(ANNOUNCE_STEP);
    }
}

fn open_send_socket(i: &Iface, loopback: bool) -> std::io::Result<UdpSocket> {
    let s = net::bind_udp(SocketAddrV4::new(i.ip, 0))?;
    if !loopback && i.index != 0 {
        net::bind_to_interface(&s, i.index)?;
    }
    Ok(s)
}
