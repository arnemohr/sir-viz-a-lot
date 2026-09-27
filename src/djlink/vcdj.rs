//! 011-T2.3 — the virtual player: number claim, keep-alives, defence.
//!
//! Pure: [`Vcdj::observe`] folds in what other devices announce and
//! [`Vcdj::tick`] advances the claim schedule; both return the datagrams to
//! send. The announcer thread (`runtime.rs`) owns the socket.
//!
//! Protocol (dysentery `startup.adoc` §CDJ Startup, generic port): three
//! hellos, three first-stage, three second-stage and three final-stage claim
//! packets, 300 ms apart, then a keep-alive every [`KEEPALIVE_INTERVAL`]. A
//! device holding the number defends it with a unicast "number in use"
//! (type `08`); a settled device may cut the final stage short with
//! "assignment finished" (type `05`).
//!
//! Number rule (spec 011 Q3a): **auto** claims 4 if no device uses it —
//! the usual 2-player booth then has a real asking number for dbserver — and
//! otherwise the lowest free number in 7..=15. If a real player later
//! claims 4, rmap **yields** (no defence) and re-claims from 7. Numbers 7+
//! (and a fixed pref number) are defended. A fixed number that is taken
//! fails loudly instead of wandering.
//!
//! Only announcement packets are ever built here — never commands.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use super::packet::{self, Packet};

/// Gap between claim-series packets.
pub const CLAIM_INTERVAL: Duration = Duration::from_millis(300);
/// Keep-alive cadence (dysentery `vcdj.adoc`: "roughly every 1.5 seconds").
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_millis(1500);
/// Watch the network this long after the first device appears before
/// choosing a number, so its keep-alives (every ~2 s) have been seen.
pub const WATCH_BEFORE_CLAIM: Duration = Duration::from_secs(4);
/// Forget a number's owner after this long without a keep-alive.
pub const IN_USE_EXPIRY: Duration = Duration::from_secs(10);
/// The number rmap prefers in auto mode.
pub const PREFERRED_NUMBER: u8 = 4;
/// Auto-mode fallback range.
pub const AUTO_RANGE: std::ops::RangeInclusive<u8> = 7..=15;

/// How rmap picks its player number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberChoice {
    /// 4 if free, else 7..=15; yield 4 to a real player.
    Auto,
    Fixed(u8),
}

/// A datagram for the announcer to send (to port 50000).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outgoing {
    Broadcast(Vec<u8>),
    Unicast(Ipv4Addr, Vec<u8>),
}

/// Where the claim is, for diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// No interface / no device seen yet, or watching before choosing.
    Waiting,
    Hello {
        sent: u8,
    },
    Stage1 {
        number: u8,
        sent: u8,
    },
    Stage2 {
        number: u8,
        sent: u8,
    },
    Stage3 {
        number: u8,
        sent: u8,
    },
    Running {
        number: u8,
    },
    Failed(String),
}

impl Phase {
    pub fn label(&self) -> String {
        match self {
            Phase::Waiting => "waiting for devices".into(),
            Phase::Hello { .. } => "announcing".into(),
            Phase::Stage1 { number, .. }
            | Phase::Stage2 { number, .. }
            | Phase::Stage3 { number, .. } => {
                format!("claiming {number}")
            }
            Phase::Running { number } => format!("player {number}"),
            Phase::Failed(why) => format!("failed: {why}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Vcdj {
    pub name: String,
    pub choice: NumberChoice,
    pub ip: Ipv4Addr,
    pub mac: [u8; 6],
    pub phase: Phase,
    next_at: Option<Instant>,
    first_device_at: Option<Instant>,
    /// Numbers other devices hold: number → (ip, last seen).
    in_use: BTreeMap<u8, (Ipv4Addr, Instant)>,
    /// Numbers that were refused during this claim attempt.
    refused: Vec<u8>,
    /// We yielded 4 once; never go back to it this session.
    yielded_preferred: bool,
    last_keepalive: Option<Instant>,
}

impl Vcdj {
    pub fn new(name: &str, choice: NumberChoice, ip: Ipv4Addr, mac: [u8; 6]) -> Self {
        Self {
            name: name.to_string(),
            choice,
            ip,
            mac,
            phase: Phase::Waiting,
            next_at: None,
            first_device_at: None,
            in_use: BTreeMap::new(),
            refused: Vec::new(),
            yielded_preferred: false,
            last_keepalive: None,
        }
    }

    /// The number we hold, once running.
    pub fn number(&self) -> Option<u8> {
        match self.phase {
            Phase::Running { number } => Some(number),
            _ => None,
        }
    }

    fn claiming(&self) -> Option<u8> {
        match self.phase {
            Phase::Stage1 { number, .. }
            | Phase::Stage2 { number, .. }
            | Phase::Stage3 { number, .. } => Some(number),
            _ => None,
        }
    }

    /// The candidate number under the current rule, or `None` if nothing is
    /// free.
    fn choose(&self, now: Instant) -> Option<u8> {
        let taken = |n: u8| {
            self.refused.contains(&n)
                || self
                    .in_use
                    .get(&n)
                    .is_some_and(|(_, t)| now.saturating_duration_since(*t) <= IN_USE_EXPIRY)
        };
        match self.choice {
            NumberChoice::Fixed(n) => (!taken(n)).then_some(n),
            NumberChoice::Auto => {
                if !self.yielded_preferred && !taken(PREFERRED_NUMBER) {
                    return Some(PREFERRED_NUMBER);
                }
                AUTO_RANGE.clone().find(|&n| !taken(n))
            }
        }
    }

    fn defends(&self, number: u8) -> bool {
        !(self.choice == NumberChoice::Auto && number == PREFERRED_NUMBER)
    }

    fn start_claim(&mut self, now: Instant) {
        match self.choose(now) {
            Some(number) => {
                self.phase = Phase::Stage1 { number, sent: 0 };
                self.next_at = Some(now);
            }
            None => {
                self.phase = Phase::Failed(match self.choice {
                    NumberChoice::Fixed(n) => format!("player {n} is in use"),
                    NumberChoice::Auto => "no free player number".into(),
                });
            }
        }
    }

    /// Another device's number is in our way: pick the next or fail.
    fn refuse(&mut self, number: u8, now: Instant) {
        if number == PREFERRED_NUMBER && self.choice == NumberChoice::Auto {
            self.yielded_preferred = true;
        }
        self.refused.push(number);
        self.last_keepalive = None;
        self.start_claim(now);
    }

    /// Fold in an announcement another device sent (`from` = its address).
    pub fn observe(&mut self, now: Instant, from: Ipv4Addr, p: &Packet) -> Vec<Outgoing> {
        let mut out = Vec::new();
        if from == self.ip {
            return out;
        }
        let (number, holder_ip, is_claim) = match p {
            Packet::KeepAlive(k) => {
                self.in_use.insert(k.device, (k.ip, now));
                self.first_device_at.get_or_insert(now);
                (k.device, k.ip, false)
            }
            Packet::ClaimStage2 { device, ip, .. } => (*device, *ip, true),
            Packet::ClaimStage3 { device, .. } => (*device, from, true),
            Packet::Hello { .. } | Packet::ClaimStage1 { .. } => {
                self.first_device_at.get_or_insert(now);
                return out;
            }
            Packet::NumberInUse { device, .. } => {
                // Someone defends `device` against us.
                if self.claiming() == Some(*device) || self.number() == Some(*device) {
                    if self.choice == NumberChoice::Fixed(*device) {
                        self.phase = Phase::Failed(format!("player {device} is in use"));
                    } else {
                        self.refuse(*device, now);
                    }
                }
                return out;
            }
            Packet::AssignmentFinished { .. } => {
                if let Phase::Stage3 { number, .. } = self.phase {
                    self.phase = Phase::Running { number };
                    self.next_at = Some(now);
                }
                return out;
            }
            _ => return out,
        };
        if Some(number) == self.number() {
            if self.defends(number) {
                out.push(Outgoing::Unicast(
                    holder_ip,
                    packet::build_number_in_use(&self.name, number, self.ip),
                ));
            } else {
                // A real player wants 4: yield it and move to 7+.
                self.refuse(number, now);
            }
        } else if Some(number) == self.claiming() && !is_claim {
            // An existing holder showed up while we were claiming.
            if self.choice == NumberChoice::Fixed(number) {
                self.phase = Phase::Failed(format!("player {number} is in use"));
            } else {
                self.refuse(number, now);
            }
        } else if Some(number) == self.claiming() && is_claim && !self.defends(number) {
            self.refuse(number, now);
        }
        out
    }

    /// Advance the schedule; returns what to send now.
    pub fn tick(&mut self, now: Instant) -> Vec<Outgoing> {
        let mut out = Vec::new();
        if matches!(self.phase, Phase::Failed(_)) {
            return out;
        }
        if self.next_at.is_some_and(|t| now < t) {
            return out;
        }
        match self.phase.clone() {
            Phase::Waiting => {
                // Claim only once the network has been watched long enough;
                // with nobody else present there is nothing to announce to.
                if let Some(first) = self.first_device_at {
                    if now.saturating_duration_since(first) >= WATCH_BEFORE_CLAIM {
                        self.phase = Phase::Hello { sent: 0 };
                        self.next_at = Some(now);
                        return self.tick(now);
                    }
                }
            }
            Phase::Hello { sent } => {
                out.push(Outgoing::Broadcast(packet::build_hello(&self.name)));
                if sent + 1 >= 3 {
                    self.refused.clear();
                    self.start_claim(now + CLAIM_INTERVAL);
                    self.next_at = Some(now + CLAIM_INTERVAL);
                } else {
                    self.phase = Phase::Hello { sent: sent + 1 };
                    self.next_at = Some(now + CLAIM_INTERVAL);
                }
            }
            Phase::Stage1 { number, sent } => {
                out.push(Outgoing::Broadcast(packet::build_claim_stage1(
                    &self.name,
                    sent + 1,
                    self.mac,
                )));
                self.phase = if sent + 1 >= 3 {
                    Phase::Stage2 { number, sent: 0 }
                } else {
                    Phase::Stage1 {
                        number,
                        sent: sent + 1,
                    }
                };
                self.next_at = Some(now + CLAIM_INTERVAL);
            }
            Phase::Stage2 { number, sent } => {
                out.push(Outgoing::Broadcast(packet::build_claim_stage2(
                    &self.name,
                    self.ip,
                    self.mac,
                    number,
                    sent + 1,
                    false,
                )));
                self.phase = if sent + 1 >= 3 {
                    Phase::Stage3 { number, sent: 0 }
                } else {
                    Phase::Stage2 {
                        number,
                        sent: sent + 1,
                    }
                };
                self.next_at = Some(now + CLAIM_INTERVAL);
            }
            Phase::Stage3 { number, sent } => {
                out.push(Outgoing::Broadcast(packet::build_claim_stage3(
                    &self.name,
                    number,
                    sent + 1,
                )));
                self.phase = if sent + 1 >= 3 {
                    Phase::Running { number }
                } else {
                    Phase::Stage3 {
                        number,
                        sent: sent + 1,
                    }
                };
                self.next_at = Some(now + CLAIM_INTERVAL);
            }
            Phase::Running { number } => {
                let due = self
                    .last_keepalive
                    .is_none_or(|t| now.saturating_duration_since(t) >= KEEPALIVE_INTERVAL);
                if due {
                    let peers = self
                        .in_use
                        .values()
                        .filter(|(_, t)| now.saturating_duration_since(*t) <= IN_USE_EXPIRY)
                        .count() as u8
                        + 1;
                    out.push(Outgoing::Broadcast(packet::build_keepalive(
                        &self.name, number, self.mac, self.ip, peers, false,
                    )));
                    self.last_keepalive = Some(now);
                }
                self.next_at = None;
            }
            Phase::Failed(_) => {}
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];

    fn ip(n: u8) -> Ipv4Addr {
        Ipv4Addr::new(169, 254, 0, n)
    }

    fn keepalive_from(n: u8) -> Packet {
        packet::parse(
            packet::PORT_ANNOUNCE,
            &packet::build_keepalive("CDJ-2000nexus", n, [0, 0, 0, 0, 0, n], ip(n), 2, false),
        )
        .unwrap()
    }

    /// Run the schedule in 100 ms steps until running (or `limit` steps).
    fn run(v: &mut Vcdj, t0: Instant, limit: usize) -> (Instant, Vec<Outgoing>) {
        let mut sent = Vec::new();
        let mut t = t0;
        for _ in 0..limit {
            sent.extend(v.tick(t));
            if v.number().is_some() {
                break;
            }
            t += Duration::from_millis(100);
        }
        (t, sent)
    }

    fn vcdj(choice: NumberChoice) -> Vcdj {
        Vcdj::new("rmap", choice, ip(99), MAC)
    }

    #[test]
    fn auto_claims_four_in_a_two_player_booth() {
        let t0 = Instant::now();
        let mut v = vcdj(NumberChoice::Auto);
        v.observe(t0, ip(1), &keepalive_from(1));
        v.observe(t0, ip(2), &keepalive_from(2));
        assert!(
            v.tick(t0 + Duration::from_secs(1)).is_empty(),
            "still watching"
        );
        let (t, sent) = run(&mut v, t0 + WATCH_BEFORE_CLAIM, 100);
        assert_eq!(v.number(), Some(4));
        // 3 hellos + 3×3 claims, all broadcast…
        assert_eq!(sent.len(), 12, "{sent:?}");
        assert!(sent.iter().all(|o| matches!(o, Outgoing::Broadcast(_))));
        // …then keep-alives carrying our number.
        let ka = v.tick(t + CLAIM_INTERVAL);
        match ka.as_slice() {
            [Outgoing::Broadcast(b)] => assert_eq!((b[0x0a], b[0x24]), (0x06, 4)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn auto_skips_to_seven_when_four_is_taken() {
        let t0 = Instant::now();
        let mut v = vcdj(NumberChoice::Auto);
        for n in 1..=4 {
            v.observe(t0, ip(n), &keepalive_from(n));
        }
        run(&mut v, t0 + WATCH_BEFORE_CLAIM, 100);
        assert_eq!(v.number(), Some(7));
    }

    #[test]
    fn yields_four_to_a_real_player_and_reclaims_seven() {
        let t0 = Instant::now();
        let mut v = vcdj(NumberChoice::Auto);
        v.observe(t0, ip(1), &keepalive_from(1));
        let (t, _) = run(&mut v, t0 + WATCH_BEFORE_CLAIM, 100);
        assert_eq!(v.number(), Some(4));
        // A player boots as 4: no defence packet, re-claim from 7.
        let claim = packet::parse(
            packet::PORT_ANNOUNCE,
            &packet::build_claim_stage2("XDJ-700", ip(4), [0; 6], 4, 1, false),
        )
        .unwrap();
        let out = v.observe(t, ip(4), &claim);
        assert!(out.is_empty(), "never defend 4 in auto mode");
        run(&mut v, t, 100);
        assert_eq!(v.number(), Some(7));
    }

    #[test]
    fn defends_seven_plus() {
        let t0 = Instant::now();
        let mut v = vcdj(NumberChoice::Fixed(9));
        v.observe(t0, ip(1), &keepalive_from(1));
        let (t, _) = run(&mut v, t0 + WATCH_BEFORE_CLAIM, 100);
        assert_eq!(v.number(), Some(9));
        let out = v.observe(t, ip(9), &keepalive_from(9));
        match out.as_slice() {
            [Outgoing::Unicast(to, bytes)] => {
                assert_eq!(*to, ip(9));
                assert_eq!(bytes[0x0a], 0x08, "number-in-use");
                assert_eq!(bytes[0x24], 9);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(v.number(), Some(9));
    }

    #[test]
    fn fixed_number_in_use_fails_loudly() {
        let t0 = Instant::now();
        let mut v = vcdj(NumberChoice::Fixed(2));
        v.observe(t0, ip(1), &keepalive_from(1));
        v.observe(t0, ip(2), &keepalive_from(2));
        run(&mut v, t0 + WATCH_BEFORE_CLAIM, 100);
        assert!(matches!(v.phase, Phase::Failed(_)), "{:?}", v.phase);
    }

    #[test]
    fn a_defence_during_the_claim_moves_on() {
        let t0 = Instant::now();
        let mut v = vcdj(NumberChoice::Auto);
        v.observe(t0, ip(1), &keepalive_from(1));
        let t = t0 + WATCH_BEFORE_CLAIM;
        for i in 0..8 {
            v.tick(t + Duration::from_millis(300 * i));
        }
        assert_eq!(v.claiming(), Some(4));
        let defence = packet::parse(
            packet::PORT_ANNOUNCE,
            &packet::build_number_in_use("XDJ-700", 4, ip(4)),
        )
        .unwrap();
        v.observe(t + Duration::from_secs(3), ip(4), &defence);
        run(&mut v, t + Duration::from_secs(3), 100);
        assert_eq!(v.number(), Some(7));
    }

    #[test]
    fn keepalives_repeat_every_interval() {
        let t0 = Instant::now();
        let mut v = vcdj(NumberChoice::Auto);
        v.observe(t0, ip(1), &keepalive_from(1));
        let (t, _) = run(&mut v, t0 + WATCH_BEFORE_CLAIM, 100);
        let mut n = 0;
        for i in 1..=30 {
            n += v.tick(t + Duration::from_millis(100 * i)).len();
        }
        assert_eq!(n, 2, "3 s after the first keep-alive: two more");
    }
}
