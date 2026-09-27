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
    /// Last metadata problem (Tier 2), for Diagnostics.
    pub meta_error: Option<String>,
    /// Doubled keep-alives (two interfaces on the DJ network).
    pub duplicates: u64,
    /// IPv4 interface names, for the pin picker.
    pub interfaces: Vec<String>,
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
    /// "Title — Artist" once metadata arrived.
    pub title: Option<String>,
    pub phrase: Option<String>,
    pub position_ms: Option<u32>,
}

/// 011-T4.4 — one metadata fetch for the worker.
#[derive(Debug, Clone)]
pub(crate) struct MetaRequest {
    pub player: u8,
    pub track: super::state::TrackRef,
    pub target_ip: Ipv4Addr,
    /// Player number to present, `None` when none is usable (4 real
    /// players): the worker then reports why instead of asking.
    pub asking: Option<u8>,
}

/// 011-T4.4 — what the worker found.
#[derive(Debug, Clone)]
pub(crate) struct MetaReply {
    pub player: u8,
    pub track: super::state::TrackRef,
    pub info: Option<Arc<super::metadata::TrackInfo>>,
    pub grid: Option<Arc<Vec<super::dbserver::GridBeat>>>,
    pub structure: Option<Arc<super::analysis::SongStructure>>,
    pub error: Option<String>,
}

pub struct DjLink {
    rx: Receiver<Received>,
    meta_tx: Sender<MetaRequest>,
    meta_rx: Receiver<MetaReply>,
    /// Last metadata problem, for Diagnostics.
    meta_error: Option<String>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    shared: Arc<Shared>,
    ports: Ports,
    state: DjLinkState,
    lock: ClockLock,
    events: Vec<DjEvent>,
    follow_deck: Option<u8>,
    /// Interface names at start (for the pin picker; enumeration is a
    /// syscall, not something to repeat every frame).
    interfaces: Vec<String>,
    pinned: Option<String>,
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
        let (meta_tx, meta_req_rx) = bounded::<MetaRequest>(64);
        let (meta_reply_tx, meta_rx) = bounded::<MetaReply>(64);
        {
            let stop = stop.clone();
            threads.push(
                std::thread::Builder::new()
                    .name("rmap-djl-meta".into())
                    .spawn(move || meta_loop(meta_req_rx, meta_reply_tx, stop))?,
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
            meta_tx,
            meta_rx,
            meta_error: None,
            stop,
            threads,
            shared,
            ports,
            state: DjLinkState::new(),
            lock: ClockLock::new(),
            events: Vec::new(),
            follow_deck: cfg.follow_deck,
            interfaces: net::interfaces().into_iter().map(|i| i.name).collect(),
            pinned: cfg.interface.clone(),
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
        // 011-T4.4 — fold in finished metadata fetches…
        while let Ok(m) = self.meta_rx.try_recv() {
            if let Some(e) = &m.error {
                self.meta_error = Some(e.clone());
            }
            self.state.apply_meta(
                m.player,
                m.track,
                m.info,
                m.grid,
                m.structure,
                &mut self.events,
            );
        }
        // …and ask for every newly loaded rekordbox track.
        let loads: Vec<(u8, super::state::TrackRef)> = self
            .events
            .iter()
            .filter_map(|e| match e {
                DjEvent::TrackLoaded {
                    player,
                    track: Some(t),
                } if t.kind == packet::TrackType::Rekordbox => Some((*player, *t)),
                _ => None,
            })
            .collect();
        for (player, track) in loads {
            if let Some(req) = self.meta_request(player, track) {
                let _ = self.meta_tx.try_send(req);
            }
        }
        &self.events
    }

    fn meta_request(&self, player: u8, track: super::state::TrackRef) -> Option<MetaRequest> {
        let target = self.state.devices.get(&track.src_player)?;
        let players: Vec<(u8, Option<u8>)> = self
            .state
            .devices
            .values()
            .filter(|d| !d.is_mixer)
            .map(|d| {
                let src = self
                    .state
                    .decks
                    .get(&d.number)
                    .and_then(|k| k.track)
                    .map(|t| t.src_player);
                (d.number, src)
            })
            .collect();
        let own = self.state.own.map(|(n, _)| n);
        Some(MetaRequest {
            player,
            track,
            target_ip: target.ip,
            asking: super::dbserver::asking_number(
                own,
                target.number,
                target.is_metadata_limited(),
                &players,
            ),
        })
    }

    /// The last metadata problem (e.g. "no free player number").
    pub fn meta_error(&self) -> Option<&str> {
        self.meta_error.as_deref()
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

    pub fn pinned_interface(&self) -> Option<String> {
        self.pinned.clone()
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
                    title: d.info.as_ref().map(|i| {
                        if i.artist.is_empty() {
                            i.title.clone()
                        } else {
                            format!("{} \u{2014} {}", i.title, i.artist)
                        }
                    }),
                    phrase: d.phrase.clone(),
                    position_ms: d.position_ms,
                })
                .collect(),
            master: self.state.master,
            locked_to: self.lock.locked_deck(),
            lock_rms_ms: self.lock.stats.rms_error_beats * 60_000.0 / bpm.max(1.0),
            meta_error: self.meta_error.clone(),
            duplicates: self.state.duplicates,
            interfaces: self.interfaces.clone(),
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

/// What one metadata fetch produced, whichever route.
#[derive(Default)]
struct Parts {
    info: Option<super::metadata::TrackInfo>,
    grid: Option<Vec<super::dbserver::GridBeat>>,
    structure: Option<super::analysis::SongStructure>,
    pwv5: Option<Vec<u8>>,
}

/// Tier 2 — ask the player's dbserver (needs an asking number).
fn fetch_dbserver(
    req: &MetaRequest,
    ports: &mut std::collections::HashMap<Ipv4Addr, u16>,
    stop: &AtomicBool,
) -> Result<Parts, super::dbserver::DbError> {
    use super::dbserver::{self, Client, DbError};
    const TIMEOUT: Duration = Duration::from_secs(3);
    let asking = req.asking.ok_or(DbError::NoAskingNumber)?;
    // Players are not ready right after boot: retry the port query with a
    // growing back-off (1 s, 2 s, 3 s).
    let port = match ports.get(&req.target_ip) {
        Some(p) => *p,
        None => {
            let mut last = DbError::NotFound;
            let mut found = None;
            for attempt in 0..4u64 {
                match dbserver::query_port(req.target_ip, TIMEOUT) {
                    Ok(p) => {
                        found = Some(p);
                        break;
                    }
                    Err(e) => last = e,
                }
                if stop.load(Ordering::Relaxed) {
                    return Err(last);
                }
                std::thread::sleep(Duration::from_secs(attempt + 1));
            }
            let p = found.ok_or(last)?;
            ports.insert(req.target_ip, p);
            p
        }
    };
    let (slot, id) = (req.track.slot, req.track.rekordbox_id);
    let mut c = Client::connect(req.target_ip, port, asking, TIMEOUT)?;
    let info = c.track_metadata(slot, id)?;
    Ok(Parts {
        info: Some(info),
        grid: c.beat_grid(slot, id).ok(),
        structure: c
            .anlz_tag(slot, id, "PSSI", "EXT")
            .ok()
            .and_then(|b| super::analysis::parse_pssi(&b)),
        pwv5: c
            .anlz_tag(slot, id, "PWV5", "EXT")
            .ok()
            .and_then(|b| super::analysis::pwv5_entries(&b).map(<[u8]>::to_vec)),
    })
}

/// Tier 3 — read the rekordbox export over the player's NFS server: no
/// player number needed, works with four real players (spec 011 §10).
fn fetch_nfs(
    req: &MetaRequest,
    libraries: &mut std::collections::HashMap<(Ipv4Addr, u8), Arc<super::library::Library>>,
) -> Result<Parts, String> {
    use super::{analysis, library, nfs};
    const TIMEOUT: Duration = Duration::from_secs(5);
    let sd = match req.track.slot {
        packet::Slot::Sd => true,
        packet::Slot::Usb => false,
        other => return Err(format!("slot {other:?} has no NFS export")),
    };
    let key = (req.target_ip, req.track.slot.byte());
    let lib = match libraries.get(&key) {
        Some(l) => l.clone(),
        None => {
            let pdb = nfs::fetch_file(req.target_ip, sd, "PIONEER/rekordbox/export.pdb", TIMEOUT)
                .map_err(|e| e.to_string())?;
            let l = Arc::new(library::parse_pdb(&pdb)?);
            libraries.insert(key, l.clone());
            l
        }
    };
    let id = req.track.rekordbox_id;
    let info = lib.track_info(id).ok_or("track not in export.pdb")?;
    let mut parts = Parts {
        info: Some(info),
        ..Default::default()
    };
    let anlz = lib
        .tracks
        .get(&id)
        .map(|t| t.analyze_path.clone())
        .unwrap_or_default();
    if anlz.ends_with(".DAT") {
        let rel = anlz.trim_start_matches('/');
        if let Ok(dat) = nfs::fetch_file(req.target_ip, sd, rel, TIMEOUT) {
            parts.grid = analysis::anlz_sections(&dat)
                .into_iter()
                .find_map(|(cc, s)| (&cc == b"PQTZ").then(|| analysis::parse_pqtz(s)).flatten());
        }
        let ext = format!("{}EXT", &rel[..rel.len() - 3]);
        if let Ok(ext) = nfs::fetch_file(req.target_ip, sd, &ext, TIMEOUT) {
            for (cc, s) in analysis::anlz_sections(&ext) {
                match &cc {
                    b"PSSI" => parts.structure = analysis::parse_pssi(s),
                    b"PWV5" => parts.pwv5 = analysis::pwv5_entries(s).map(<[u8]>::to_vec),
                    _ => {}
                }
            }
        }
    }
    Ok(parts)
}

/// 011-T4.4 / T5.x — the metadata worker, off the frame thread: dbserver
/// first when a player number is usable, else (or on failure) the export
/// over NFS; then the track signature. Cached per (source, slot, id).
fn meta_loop(rx: Receiver<MetaRequest>, tx: Sender<MetaReply>, stop: Arc<AtomicBool>) {
    use std::collections::HashMap;
    type Key = (u8, u8, u32);
    let mut cache: HashMap<Key, MetaReply> = HashMap::new();
    let mut ports: HashMap<Ipv4Addr, u16> = HashMap::new();
    let mut libraries: HashMap<(Ipv4Addr, u8), Arc<super::library::Library>> = HashMap::new();
    while !stop.load(Ordering::Relaxed) {
        let req = match rx.recv_timeout(RECV_TIMEOUT) {
            Ok(r) => r,
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
            Err(_) => return,
        };
        let key: Key = (
            req.track.src_player,
            req.track.slot.byte(),
            req.track.rekordbox_id,
        );
        if let Some(hit) = cache.get(&key) {
            let mut r = hit.clone();
            r.player = req.player;
            let _ = tx.try_send(r);
            continue;
        }
        let parts = match fetch_dbserver(&req, &mut ports, &stop) {
            Ok(p) => Ok(p),
            Err(db_err) => fetch_nfs(&req, &mut libraries)
                .map_err(|nfs_err| format!("dbserver: {db_err}; NFS: {nfs_err}")),
        };
        let reply = match parts {
            Ok(mut p) => {
                if let (Some(info), Some(grid), Some(pwv5)) =
                    (p.info.as_mut(), p.grid.as_ref(), p.pwv5.as_ref())
                {
                    info.signature = super::signature::track_signature(
                        &info.title,
                        &info.artist,
                        info.duration_s,
                        pwv5,
                        grid,
                    );
                }
                let r = MetaReply {
                    player: req.player,
                    track: req.track,
                    info: p.info.map(Arc::new),
                    grid: p.grid.map(Arc::new),
                    structure: p.structure.map(Arc::new),
                    error: None,
                };
                cache.insert(key, r.clone());
                r
            }
            Err(e) => {
                tracing::info!(player = req.player, error = %e, "DJ Link metadata unavailable");
                MetaReply {
                    player: req.player,
                    track: req.track,
                    info: None,
                    grid: None,
                    structure: None,
                    error: Some(e),
                }
            }
        };
        let _ = tx.try_send(reply);
    }
}

fn open_send_socket(i: &Iface, loopback: bool) -> std::io::Result<UdpSocket> {
    let s = net::bind_udp(SocketAddrV4::new(i.ip, 0))?;
    if !loopback && i.index != 0 {
        net::bind_to_interface(&s, i.index)?;
    }
    Ok(s)
}
