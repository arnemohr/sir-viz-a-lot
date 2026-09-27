# 011 — Pro DJ Link input (native Rust port of beat-link core)

Status: **implemented** (branch `011-pro-dj-link`, 2026-09-27) except the hardware-in-the-loop runs; see `011-pro-dj-link-tasks.md` for status and `011-pro-dj-link-sources.md` for the clean-room log and deviations. Originally a planning doc. Author: Claude, with Arne, 2026-09-24.

**Rev 2 (2026-09-27).** Folds in two Fable reviews (code/design and protocol) and the conversation decisions:
- rmap stays a **virtual player**: keep-alives only, never commands.
- **NFS is kept**. The players' built-in NFSv2 servers carry Tier 3 and are the metadata route when 4 real players are on the network.
- XDJ-700 firmware evidence is added (§10).
- The M0 phase-site inventory, frame order and Clock API semantics are completed (§6.2).

> **Language note.** The brief described an "R port". rmap is Rust (`Cargo.toml:1-7`), and Arne confirmed on 2026-09-24 that this means a native Rust port. The brief's R-specific items (Rcpp, `later`, DESCRIPTION, "base R has no UDP") are therefore answered in their Rust form in §7 and §8.

**Citation shorthand**

| Prefix | Location | Snapshot |
|---|---|---|
| **BL/** | beat-link `src/main/java/org/deepsymmetry/beatlink/` | @`ef0aaa1`, 2026-06-21 |
| **DY/** | dysentery `doc/modules/ROOT/pages/` | @`f62a24b`, 2026-08-02 |
| **CAP** | dysentery `doc/assets/captures/README.md` | CDJ-2000NXS fw 1.44 captures, July 2026 |
| **CD/** | crate-digger repo root | @`7c9d535`, 2026-09-11 |
| **RC/** | rekordcrate repo root | 2026-09-06 |

- Offsets are hex, absolute from byte 0 of the UDP payload.
- Anything not verified against source or docs is marked `[unverified]`.

---

## 1. Goal & non-goals

**Goal:** rmap follows a Pioneer Nexus-era booth live, with the tempo master as the single show clock. That covers BPM, phase and downbeat, plus deck state (playing, on-air, master), track identity and, later, rekordbox analysis (beat grid, phrases). Rig effects, WGSL patterns, modulators and quantised cues follow without re-authoring.

**Gains**

- **G1.** `Clock` phase-locks to the DJ Link tempo master. Every consumer that already reads `Clock` follows automatically, because the per-consumer table in `specs/009-clock-time-decision.md:50-64` all derives from `Clock`.
- **G2.** Deck state is available as modulator sources and cue triggers: on-air, playing, master change, track change.
- **G3.** Tier 2/3 add track metadata, beat grid, song-structure phrases and track signatures, so a cue can target a track or a phrase.
- **G4.** Any mix of CDJ-2000NXS / NXS2 / XDJ-1000 / XDJ-700 works on one network.

**Non-goals (v1 of this spec)**

- Ableton Link. electro is not Link: it is a Java metronome (electro `README.md:7-12`). Link lives in `carabiner` (GPL-2.0) and is out of scope.
- Sending commands to players: sync control, fader start, on-air, load track, becoming tempo master, sending beats or status. beat-link has these (`BL/VirtualCdj.java` `sendSyncModeCommand`, `appointTempoMaster`, `sendLoadTrackCommand`, `becomeTempoMaster`, `setSendingStatus`). rmap listens and announces only.
- dbserver menu browsing (`MenuLoader`), album art (`ArtFinder`), audio streaming.
- CDJ-3000 / XDJ-AZ / XDJ-XZ / Opus Quad special cases, beyond not crashing on their packets (`BL/DeviceFinder.java` Opus/XDJ-AZ branches; DY/startup.adoc §xdj-xz-limitations).
- Precise-position packets. They are CDJ-3000 only (DY/beats.adoc §Absolute Position Packets; `BL/PrecisePosition.java`).
- Windows/Linux networking. v1 is macOS-only (`CLAUDE.md`).
- Running beside rekordbox on the same Mac. They fight over the ports (beat-link `README.md` §Compatibility).

---

## 2. Current state of rmap

Stack: Rust 2024 (`Cargo.toml`), no tokio (`CLAUDE.md` §Dependency constraints). Networking is `std::net::UdpSocket` plus `std::thread` plus `crossbeam-channel` bounded queues. There is no socket2.

| Area | What exists | Ref | Touched? |
|---|---|---|---|
| Show clock | `Clock`: musical time = `anchor_musical + (now−anchor_wall)×speed`; `bpm: f32`; `set_bpm` only clamps (no re-anchor); `tap_at` snaps to the bar boundary; 4/4 hard-coded | `src/clock.rs:139-159,192-200,283-285,301-336` | **Yes, core change** |
| Beat phase | Not stored. Derived from `t_secs` + `bpm` in 11 places: see the full inventory in §6.2 item 2. Duration-only uses are safe: `booth/{pump,riser,director,strokes}.rs`, `src/lighting/chase.rs:144` | `src/app.rs:891,1198`; `src/rig/effects/shared/phase.rs:42,64,72`; `src/rig/effects/{chase.rs:94,gradient.rs:87-88,breathe.rs:96-97}`; `src/render/patterns/gpu.rs:112,126`; `src/render/patterns/manifest.rs:82`; `src/modulators/mod.rs:125,159`; `src/ui/inspector/content.rs:541`; `src/transport/mod.rs:282-291`; `src/clock.rs:329` | **Yes** |
| Clock decision | Option A: pause/speed inside `elapsed()`; MIDI clock "BPM only… never re-anchors" | `specs/009-clock-time-decision.md:45-46,50-64,62` | Amended by this spec |
| External BPM precedent | MIDI clock → `Arc<RwLock<Option<f32>>>`; frame loop calls `set_bpm` when the difference is >0.1 BPM (phase jumps); MTC → `Arc<Mutex<Option<TimecodePosition>>>` | `src/sync/midi_clock.rs`; `src/sync/mtc.rs`; `src/app.rs:5875-5893` | **Yes**, same fix |
| Live input | `trait Source { fn poll(&mut self) -> Vec<Command>; }`. OSC: `UdpSocket::bind(0.0.0.0:8765)`, 250 ms read timeout, thread `rmap-osc-recv`, `bounded(256)` + `try_send`, `AtomicBool` stop + join on `Drop` | `src/controls/mod.rs:180-183`; `src/controls/osc.rs:44,99-164,254-262` | Template only |
| `InputState` | Dead code. The frame loop polls keyboard/midi/osc directly | `src/controls/mod.rs:188-206`; `src/app.rs:5916-5925` | No; root `CLAUDE.md:97` is stale |
| Commands | `enum Command` (binary-only); `apply_command -> SideEffect{None, RebuildLayers}`; `TapSource{Keyboard,Midi,Osc}` | `src/controls/mod.rs:51-175`; `src/app.rs:1292,1719-1725`; `src/clock.rs:12-16` | Small |
| Modulators | `enum Modulator{Static,Sine,Triangle,Noise,Bpm,Audio,OscBound,MidiBound}`, serde; `Bpm` phase = `t×bpm`; provider pattern `OnceLock<Arc<dyn OscProvider>>` | `src/modulators/mod.rs:57-183`; `src/modulators/osc.rs:19-45` | **Yes**, new variant |
| Event counters | Onset/kick as wrapping `*_seq` + `SeqTracker::take` (hop rate ≠ frame rate) | `src/modulators/onset.rs:155-196,411-430` | Template |
| Rig | `EffectInput{t_secs, beat_phase, bar_phase, bpm, audio, …, prev_t_secs, …}` (`Copy`); effects read time only through `EffectInput`; edges only via `shared::crossed/crossings` | `src/rig/effects/mod.rs:389-436`; `src/rig/CLAUDE.md:140-143,201-207` | **Yes**, fields |
| Rig tick / Art-Net | `tick_rig` on output 0 per frame; `RigArtNet` → `LightingThread` at 44 Hz, `bounded(4)`, socket `0.0.0.0:0` broadcast, dst 6454 | `src/app.rs:872-975,6092`; `src/lighting/thread.rs:1-80`; `src/lighting/transport.rs:60-61`; `src/rig/net.rs:25` | No; latency budget input |
| Transport | `TransportState::tick(delta_s,bpm,cues)`: quantise → timecode triggers → fade/follow. `beat_elapsed_s` only accumulates and is never reset, although the doc says it is | `src/transport/mod.rs:97-130,158-224,160,125-126,269-311` | **Yes**, grid fix + trigger |
| Quantise grids | Two independent grids: `Project.quantize_bars` via Clock `bar_index`, and per-cue `bpm_quantize` via `beat_elapsed_s` | `src/app.rs:1231-1280`; `src/transport/mod.rs:269-298` | **Yes**, unify |
| Scene/cue model | `type Scene = Cue`; `Cue{snapshot, in/hold/out, fire_mode, bpm_quantize, timecode_trigger, *_binding, *_osc}`, all newer fields `#[serde(default)]`; schema v20 | `src/project/schema.rs:10,1310,1318-1446,1545` | **Yes**, trigger field (v21) |
| Mutations / migrate | `enum Mutation` + `ReverseStorage`; chained `migrate_with`; cue snapshots need migration (restore_scene never migrates) | `src/project/command.rs:183-193,3131`; `src/project/migrate.rs:37-214`; `src/project/CLAUDE.md:9,20-28,55-69` | **Yes**, stamp bump |
| Frame loop | `RedrawRequested`: pending cue → MTC → MIDI-clock BPM → `musical_delta` + `transport.tick` → source poll → `apply_command` → … → `tick_rig` → render | `src/app.rs:5859-6105` | **Yes**, one block |
| UI | Registries; `ShowSection` Diagnostics rows; top-bar `♩{bpm} (tap source)`; perform-bar meters; `UiAction` exhaustive match; binding picker `BindingSource` | `src/ui/CLAUDE.md:18-56`; `src/ui/inspector/show.rs:9-11,497-578`; `src/ui/topbar.rs:322-414`; `src/ui/performbar.rs:426-540`; `src/ui/action.rs:25-129`; `src/windows/components/binding_picker.rs:14-41` | **Yes**, small |
| Prefs | `~/Library/Preferences/rmap.toml`, unknown keys ignored | `src/app/prefs.rs:1-30,54-58` | **Yes**, session settings |
| Tests | nextest, inline `#[cfg(test)]`, proptest, loopback UDP wire tests (`127.0.0.1:0`), `Clock::for_test`, `*_at(Instant)` | `tests/rig_blackout.rs:195,260,321`; `src/clock.rs:389-424`; `src/rig/CLAUDE.md:239-240` | Pattern reused |
| **Spec conflict** | 010 D3: "the show clock is the grid"; Non-goal: "**DJ-Link … in rmap** … rmap does not grow a second one" | `specs/010-booth-effects.md:95-101,715-716`; `src/rig/effects/booth/strokes.rs:24-28` | **Needs amendment** (Q1) |
| Roadmap | No DJ Link mention; "huge protocol surface area early" is postponed; every show-critical event must fan out in the same frame | `specs/roadmap.md:46-48,519-521,844-845` | Tiering respects this |

Invariants the port must keep:
- No `Instant::now()` in content (`src/rig/CLAUDE.md:140-143`).
- The render thread never blocks (`src/render/CLAUDE.md:38`).
- No panics on live paths: `release-show` sets `panic=abort` (`src/render/CLAUDE.md:55,64-66`).
- A new `Modulator` variant must exist regardless of cargo features (`src/modulators/mod.rs:85-89`).
- Keep `Command` separate from `Mutation` (`src/project/CLAUDE.md:55-57`).
- Session state is not serialised (`src/transport/mod.rs:6-8`).

---

## 3. Source inventory

**Tiers:** M = MVP, 2 = metadata, 3 = media/analysis, — = not ported.

| beat-link component | Role | Protocol / port | Tier | Ref |
|---|---|---|---|---|
| `Util` (header, `PacketType`, BE numbers, pitch) | Framing: magic `Qspt1WmJOL`, type at 0x0a; `NEUTRAL_PITCH=0x100000` | all UDP | M | `BL/Util.java`; DY/packets.adoc |
| `DeviceFinder` + `DeviceAnnouncement` | Keep-alive listener, device table, expiry 10 s, collision detection | UDP 50000 bcast, type 0x06, 0x36 B | M | `BL/DeviceFinder.java`; `BL/DeviceAnnouncement.java`; DY/startup.adoc |
| `BeatFinder` + `Beat` | Beat packets: BPM, pitch, beat-in-bar, next-beat ms | UDP 50001 bcast, type 0x28, 0x60 B | M | `BL/BeatFinder.java`; `BL/Beat.java`; DY/beats.adoc |
| `BeatFinder` on-air | Channels on air (DJM) | UDP 50001, type 0x03 | M | `BL/BeatFinder.java`; DY/mixer_integration.adoc |
| `VirtualCdj` (receive + announce + claim + defend) | Announce so players unicast status; claim number; master state machine | UDP 50000 send, 50002 recv | M | `BL/VirtualCdj.java`; DY/vcdj.adoc; DY/startup.adoc |
| `CdjStatus` / `MixerStatus` | Deck state, flags, beat number, track ref | UDP 50002 unicast, 0x0a / 0x29 | M | `BL/CdjStatus.java`; `BL/MixerStatus.java`; DY/vcdj.adoc |
| `MasterListener` logic (`processUpdate`) | Tempo-master tracking, handoff observation | derived | M | `BL/VirtualCdj.java`; DY/sync.adoc |
| `ConnectionManager` | dbserver port discovery, pool, asking-number choice | TCP 12523 → 1051 | 2 | `BL/dbserver/ConnectionManager.java`; DY/track_metadata.adoc |
| `dbserver.{Client,Message,Field*}` | Request/response codec | TCP 1051 | 2 | `BL/dbserver/*.java` |
| `MetadataFinder` (+ media query) | Track metadata per deck; mount tracking | TCP + UDP 50002 type 0x05/0x06 | 2 | `BL/data/MetadataFinder.java`; DY/media.adoc |
| `CueList` | Hot/memory cues (0x2104 / 0x2b04) | TCP | 2 | `BL/data/CueList.java` |
| `BeatGridFinder` | Beat grid (0x2204), or ANLZ `PQTZ` | TCP / NFS | 3 | `BL/data/BeatGridFinder.java` |
| `TimeFinder` | Interpolated track position from beat number + grid | derived | 3 | `BL/data/TimeFinder.java` |
| `WaveformFinder` | Preview/detail waveforms (`PWV4/5` preferred) | TCP / NFS | 3 (display-only; low priority) | `BL/data/WaveformFinder.java` |
| `AnalysisTagFinder` | Generic ANLZ tag fetch (`PSSI` phrases) | TCP 0x2c04 / NFS | 3 | `BL/data/AnalysisTagFinder.java` |
| `SignatureFinder` | SHA-1 track signature (title, artist, duration, PWV5, beat grid) | derived | 3 | `BL/data/SignatureFinder.java:282-333` |
| `CrateDigger` (beat-link) + crate-digger `FileFetcher` | NFSv2 fetch of `export.pdb` + ANLZ; metadata provider before dbserver | UDP 111 portmap, mountd (via GETPORT; 48276 seen), 2049 nfsd | 3 | `BL/data/CrateDigger.java`; `CD/src/main/java/org/deepsymmetry/cratedigger/FileFetcher.java` |
| crate-digger `Database` / `.ksy` | PDB / ANLZ parsing | file | 3 (use `rekordcrate`) | `CD/src/main/kaitai/rekordbox_{pdb,anlz}.ksy` |
| `BeatSender`, status sender, commands | Sending beats/status/commands | UDP 50001/50002 | — | `BL/BeatSender.java` |
| `MenuLoader`, `ArtFinder` | Menus, art | TCP | — | `BL/data/MenuLoader.java`, `ArtFinder.java` |
| `VirtualRekordbox`, `OpusProvider` | Opus Quad | — | — | `BL/VirtualCdj.java` |
| electro | Metronome for BeatSender | — | — (rmap `Clock` replaces it) | electro `README.md:7-12` |

---

## 4. Feature tiers

**MVP — "follow the booth"**
- DeviceFinder: device list (name, number, IP, MAC, model), expiry after 10 s without a keep-alive (`BL/DeviceFinder.java` `MAXIMUM_AGE`).
- BeatFinder: beat packets from any deck. Effective BPM = BPM × pitch / 0x100000 (`BL/Beat.java` `getEffectiveTempo`).
- VirtualCdj (receive only):
  - Announces keep-alives on number ≥7 by default.
  - Receives CDJ/mixer status: tempo, pitch, beat-in-bar, absolute beat number, the playing/master/sync/on-air flags at 0x89, track source (player, slot, type, rekordbox id).
  - Status is unicast only to announced peers, so a passive listener never sees it (CAP; DY/vcdj.adoc §Creating a Virtual CDJ).
- Clock lock to the master deck, and a DJ Link modulator source.
- Cue triggers: on-air, master change, track change (by source player + rekordbox id).
- Diagnostics UI.

**Tier 2 — track metadata via dbserver**
- Title, artist, album, key, BPM, duration, genre, colour, comment (0x2002 / 0x2202), plus cue list (0x2b04 with fallback 0x2104) (`BL/data/MetadataFinder.java`; DY/track_metadata.adoc).
- Asking-number choice per `BL/dbserver/ConnectionManager.java` `chooseAskingPlayerNumber`: own 1–4, else borrow an idle real 1–4, else fail over to Tier 3.
- Match rules for cue triggers: title/artist.

**Tier 3 — media + analysis (CrateDigger equivalent)**
- NFSv2 client: portmap GETPORT, MOUNT v1 `MNT`, NFS v2 `LOOKUP` per path element, `READ` (`CD/…/FileFetcher.java:142-147,162,265-287,326`; `CD/src/main/rpc/{mount,nfs}.x`).
- `export.pdb` → track table (via `rekordcrate`, RC/`src/pdb/mod.rs:78-141`).
- ANLZ `.DAT` / `.EXT`: beat grid `PQTZ`, cues `PCOB` / `PCO2`, waveforms `PWAV` / `PWV3` / `PWV4` / `PWV5`, song structure `PSSI` with XOR unmask (RC/`src/anlz.rs:54-128,777-842`; RC/`src/xor.rs`; `CD/src/main/kaitai/rekordbox_anlz.ksy:438-476`).
- TimeFinder: position = f(status beat number, beat grid, pitch, elapsed) (`BL/data/TimeFinder.java` `interpolateTimeSinceUpdate`).
- Phrase triggers: intro, verse, chorus, … from `PSSI`, when the export has it. Needs a rekordbox 6+ export (DY/track_metadata.adoc §Requesting Song Structure). NXS2-era media coverage is `[unverified]`.
- Track signature: SHA-1 exactly as `BL/data/SignatureFinder.java:301-333` computes it. This gives a stable cross-media track key.
- NFS is the only metadata route when 4 real players occupy 1–4 (DY/missing.adoc §four-players; beat-link `README.md:345-366`).

---

## 5. Integration architecture options

All three options share the pure layers: `src/djlink/` packet codecs, state machine, and later dbserver/NFS. They differ in **how the data enters rmap's frame loop and `Clock`**.

**Option A: `djlink` as a sibling input subsystem with a Clock lock (the MIDI-clock pattern, fixed).**
- New lib module `src/djlink/` owns its threads and publishes a `DjLinkSnapshot` plus an event queue.
- The frame loop calls `djlink.poll(now)` in the slot where the MIDI-clock block runs today (`src/app.rs:5885-5893`). It feeds a pure `ClockLock` that calls new phase-continuous `Clock` methods.
- Deck values reach content via a `Modulator::DjLink` variant, a provider (`OnceLock`, like `src/modulators/osc.rs:19-45`) and new `EffectInput` fields.
- Discrete events reach `TransportState::tick` as triggers.

**Option B: generalise `sync/` into an `ExternalClock` arbiter first.**
- Refactor MIDI clock, MTC and tap into a `trait ClockSource` with priority and arbitration (`src/sync/*`, `src/app.rs:5875-5893`, `TapSource` → `ClockSource`).
- DJ Link becomes one implementation. Operator chooses the source; arbitration handles loss.

**Option C: event-bus refactor.**
- Revive `InputState` as a typed event bus (`enum InputEvent{Command, Tempo, Beat, Deck, Track…}`) that all sources publish to (`src/controls/mod.rs:180-206`).
- Consumers (clock, transport, rig, UI) subscribe. Keyboard/MIDI/OSC get migrated onto it.

| Criterion | A: sibling + ClockLock | B: ExternalClock arbiter | C: event bus |
|---|---|---|---|
| Fit with existing code | High: mirrors OSC thread pattern (`src/controls/osc.rs:99-164`), MIDI-clock slot, provider `OnceLock` | Medium: sensible abstraction, but only 2–3 sources today | Low: `Source→Command` works; bus duplicates `Command`/`UiAction` split (`src/project/CLAUDE.md:55-57`) |
| Changes to existing code | `Clock` (+4 methods, beats accumulator), 11 phase call sites (§6.2 item 2), `EffectInput` +3 fields, `Modulator` +1 variant, `Cue` +1 field (v21), transport grid fix, one app.rs block, 2 UI rows | A's changes + `sync/` rewrite, `TapSource` replacement, top-bar source picker | A's changes + rewrite of 3 sources, `apply_command` path, `Command` enum usage in ~all UI |
| Refactor size | Medium, localised (Clock is the only deep change) | Medium-large | **Major** |
| Testability | Pure `DjLinkState`/`ClockLock` driven by timestamped fixtures; Clock deterministic via `*_at` | Same, plus arbitration matrix | Harder: ordering across subscribers |
| Latency | Snapshot read once per frame + receive-time stamps → phase error independent of frame time (§8) | Same | Same or worse (extra hop) |
| Maintenance | One new module; MIDI clock gets the same phase fix for free | Cleaner long-term if more sources come (LTC, Link) | Largest surface; contradicts roadmap "postpone protocol surface" (`specs/roadmap.md:844-845`) |
| Risk | Clock change touches every musical consumer → needs regression net | Same + arbitration UX undecided | High |

**Recommendation: Option A.**
- It fits the existing input idiom exactly: a thread plus a bounded channel plus a per-frame drain.
- It honours D3's "one grid" argument (`specs/010-booth-effects.md:95-101`): the CDJ does not add a second grid, it *drives* the one `Clock`.
- The only deep change, making `Clock` phase-continuous, is needed by any option and also fixes the existing MIDI-clock phase jump (`src/app.rs:5885-5893`).

**Rejected**
- **B:** deferred, not rejected outright. A `ClockSource` enum (A §6.2) is the seed. Promote it to B if LTC or Link lands (roadmap Phase 6, `specs/roadmap.md:519-521`).
- **C:** a major refactor with no user-visible gain. It re-litigates the `Command`/`Mutation` separation and the dead `InputState` for one new source.

---

## 6. Recommended architecture in detail

### 6.1 Placement

In `src/lib.rs` (pure plus threads; testable without the binary) → `pub mod djlink` behind `#[cfg(feature = "djlink")]`.

| File | Contents | Tier | Mirrors |
|---|---|---|---|
| `src/djlink/mod.rs` | `DjLink` handle, `DjLinkConfig`, `DjLinkSnapshot`, `DjEvent`, re-exports | M | `src/controls/osc.rs` |
| `src/djlink/packet/{mod,header,keepalive,claim,beat,cdj_status,mixer_status,on_air}.rs` | Non-panicking parsers (`&[u8] -> Result<T, PacketError>`) and builders (keep-alive, claim, defend). Sized by datagram length, not `lenr` (XDJ-1000, `BL/CdjStatus.java:673-681`) | M | `BL/Util.java`, `BL/*Status.java`, `BL/Beat.java` |
| `src/djlink/net.rs` | socket2 setup: bind 50000/50001/50002, broadcast, interface pinning; `libc::getifaddrs` for IPv4 (M1) and the AF_LINK MAC (M2). Packets are stamped with `Instant::now()` immediately after `recv_from` returns. No kernel `SO_TIMESTAMP`: it is wall-clock `timeval`, which can't be compared with `Instant` | M | `BL/DeviceFinder.java`, `BL/VirtualCdj.java` |
| `src/djlink/devices.rs` | Device table, expiry, collision detection | M | `BL/DeviceFinder.java` |
| `src/djlink/vcdj.rs` | Number claim (hello ×3 → stage1 ×3 → stage2 ×3 → stage3 ×3), keep-alive sender, defend | M | `BL/VirtualCdj.java` `claimDeviceNumber` |
| `src/djlink/state.rs` | Pure `DjLinkState::apply(Packet, Instant) -> Vec<DjEvent>`: decks, master tracking, handoff | M | `BL/VirtualCdj.java` `processUpdate` |
| `src/djlink/clock_lock.rs` | Pure phase/tempo lock → `ClockCorrection` | M | new (replaces electro/TimeFinder for tempo) |
| `src/djlink/provider.rs` | `DjLinkProvider` trait + `OnceLock` install for `Modulator::DjLink` | M | `src/modulators/osc.rs:19-45` |
| `src/djlink/dbserver/{field,message,client,pool}.rs` | Codec, handshake, 12523 port discovery, asking-number choice | 2 | `BL/dbserver/*` |
| `src/djlink/metadata.rs` | Worker thread + LRU cache keyed by (player, slot, rekordbox id) | 2 | `BL/data/MetadataFinder.java` |
| `src/djlink/nfs/{xdr,rpc,portmap,mount,nfs2,fetch}.rs` | Minimal ONC-RPC/NFSv2 over UDP | 3 | `CD/…/FileFetcher.java`, `CD/src/main/rpc/*.x` |
| `src/djlink/library.rs` | `rekordcrate` PDB/ANLZ → `TrackInfo`, `BeatGrid`, `Phrases`, `Waveform` | 3 | `BL/data/CrateDigger.java` |
| `src/djlink/position.rs` | Track position interpolation | 3 | `BL/data/TimeFinder.java` |
| `src/djlink/signature.rs` | SHA-1 signature | 3 | `BL/data/SignatureFinder.java:301-333` |
| `src/ui/inspector/show.rs` (existing) | "DJ Link" group in the Diagnostics area | M | — |
| `src/ui/browser/decks.rs` (new) | Deck strip: 1–4 (+mixer), BPM, playing/on-air/master, track | 2 | `src/ui/CLAUDE.md` "add a section in 2 files" |

### 6.2 Changes to existing code (description only)

1. **`src/clock.rs` (M0, deepest change).**
   - **Accumulator.** Add a stored beat accumulator `anchor_beats: f64`, re-anchored together with `anchor_musical`. `beats_at(now) = anchor_beats + (musical_at(now) − anchor_musical) × bpm/60`.
   - **Invariant.** After the first tempo change, `t_secs × bpm / 60 ≠ beats()`: they are off by `t × Δbpm / 60`, which is 30 beats after 1 h with Δ = 0.5 BPM. So **no consumer may derive phase from `t_secs` and `bpm`** (item 2).
   - **`set_bpm_at(now, bpm)` is phase-continuous.** It re-anchors beats at `now`, then changes `bpm`. `t_secs` is untouched, so `Sine{period_s}` etc. don't jump. `set_bpm` becomes `set_bpm_at(Instant::now(), ..)`.
   - **`nudge_phase(now, delta)`** is an instantaneous `anchor_beats += delta` at `now`.
     - Positive deltas are applied as-is.
     - Negative deltas are **never applied as a backwards step**. Instead the correction lowers the effective rate by up to 2 % until the error is absorbed, so `beats()` stays **monotonic** and `crossed` never goes silent.
   - **`align_beat_at(now, beat_in_bar, frac)`** snaps to the **nearest** beat whose `floor(beats) mod 4 == beat_in_bar − 1`. It is reserved for initial lock and after freewheel. If the snap would move `beats` backwards, it moves forward to the next matching beat instead: monotonicity again.
   - **`beats_at(t)` for `t < anchor_wall`** uses a one-deep history of the previous anchor segment. So a beat packet received before this frame's correction is evaluated on the segment that was live at `rx`. Earlier instants clamp to the older anchor.
   - **`tap_at`** snaps **`anchor_beats` only**, down to the last bar boundary (beat 1). `t_secs` is no longer moved back (today: `src/clock.rs:329-335`).
     - Documented behaviour change: Sine/Triangle/Noise modulators stop jumping on tap.
     - `musical_delta` (`:218-224`) stays correct because musical time is continuous.
     - The tests at `src/clock.rs:493-530` and 009's `tap_tempo_still_re_anchors_at_speed_two` are rewritten to assert on `beats()`.
   - **`ClockSource{Internal, MidiClock, DjLink}` is an operator selection (Q1).** Exactly one source is authoritative. It is a session pref `clock.source`, Internal by default.
     - Internal: tap, keyboard and OSC taps.
     - Only the selected external source may call `set_bpm_at` / `nudge_phase` / `align_beat_at`. Others are drained and ignored, but still shown in Diagnostics.
     - A tap while an external source is selected is ignored, with a toast (Q6).
     - If the selected source goes silent, the Clock freewheels, the source stays selected, and a warning chip shows (Q1b).
     - `TapSource` stays as the tap label.
   - **Test constructors.** `Clock::for_test` / `set_elapsed` (`:389-424`) keep their signatures and maintain the invariant `beats == elapsed × bpm / 60` by setting `anchor_beats` with `anchor_musical`.
   - Pause and speed behave as today: `beats` advances with musical time, so it freezes while paused and scales with speed.
2. **Phase call sites.** All of these read `beats` / `prev_beats` instead of `t×bpm/60`:

   | Site | Change |
   |---|---|
   | `src/app.rs:891` (`tick_rig` beat/bar phase) | from `clock.beats()` |
   | `src/app.rs:1198` (`bar_index`) | `floor(beats/4)` |
   | `src/rig/effects/shared/phase.rs:42,64,72` (`bar_index`, `beats`, `prev_beats`, `crossed`, `crossings`) | take `input.beats` / `input.prev_beats` |
   | `src/rig/effects/chase.rs:94` | `input.beats` |
   | `src/rig/effects/gradient.rs:87-88` | `input.beats / (bars × 4)` |
   | `src/rig/effects/breathe.rs:96-97` | `input.beats / (bars × 4)` |
   | `src/render/patterns/gpu.rs:112` (beat/bar phase) and **`:126` (`bar_index` field → `prelude.wgsl:226`)** | from the new `PatternFrame.beats` (values only; the uniform layout is unchanged, per `src/render/CLAUDE.md:50`) |
   | `src/render/patterns/manifest.rs:82` + `src/modulators/mod.rs:125,159` (`Modulator::Bpm`, **two production paths**: pattern params and Look chain via `value(clock)`) | `value_at(t, bpm)` → `value_at(TimeSample{t, bpm, beats})`; `value(clock)` passes `clock.beats()` |
   | `src/ui/inspector/content.rs:541` (inspector preview builds `EffectInput` by hand) | fill `beats` / `prev_beats` |
   | `src/transport/mod.rs:282-291` | item 4 |
   | `src/clock.rs:329` (tap snap) | item 1 |

   - Safe, leave as is (durations, not phase): `booth/pump.rs:437`, `booth/riser.rs:410`, `booth/director.rs:736`, `booth/strokes.rs:514`, `src/lighting/chase.rs:144` (integrates `dt`).
   - **Guard:** a source-scan test fails CI if a `* bpm / 60` / `60.0 / bpm` *phase* derivation appears in `src/` outside `clock.rs` and an allow-list of the duration sites above.
3. **`src/rig/effects/mod.rs:389-436` `EffectInput`:**
   - Add `beats: f64` and `prev_beats: f64`. They are f64 because an f32 beat count loses about 4 ms of precision after 10 h. Derived phases (`beat_phase`, `bar_phase`) stay f32.
   - **`prev_beats` is stored, never derived.** `EffectSlot` gains `prev_beats` (last frame's `beats`), set next to `prev_t` at `src/rig/runtime.rs:827` and seeded `= beats` on a fresh slot. Deriving it from `prev_t_secs × bpm` would bring the BPM-step jump back into `crossed` / `crossings`.
   - `EffectInput::STILL` (`:446`) sets both to `0.0`. The hand-built harnesses in `tests/booth_golden.rs:174-190` and `content.rs:541` fill both.
   - Add `deck: Option<&'a DeckContext>` (master deck: playing, on-air, beat-in-bar, `track_seq`, and `phrase` in Tier 3). `STILL` sets `None`.
4. **`src/transport/mod.rs`:**
   - `tick(delta_s, bpm, cues)` → `tick(delta_s, beats, cues)`. The accumulating `beat_elapsed_s` (`:160,269-298`) is removed.
   - `TransportState` keeps `last_beats`. `check_quantize_boundary` becomes a floor-crossing test (`floor(beats/4/n) > floor(last_beats/4/n)`), with no one-frame window.
   - `process_pending_cue` (`src/app.rs:1231-1280`) uses the **same** helper on the same `beats` read. That is how the two grids are unified.
   - Add a `check_djlink_triggers(events, cues)` step next to `check_timecode_triggers` (`:171-176`).
5. **`src/project/schema.rs`:**
   - `Cue` gains `#[serde(default)] djlink_trigger: Option<DjTrigger>` (`:1318-1446`).
   - `Modulator::DjLink{source: DeckValue, scale, offset}` is compiled unconditionally (`src/modulators/mod.rs:85-89`).
   - Bump `CURRENT_SCHEMA_VERSION` to 21 (`:10`) with a stamp-only migrate step (`src/project/migrate.rs`, precedent v16→17, v19→20), including cue snapshots per `src/project/CLAUDE.md:64-69`.
6. **`src/app.rs`:**
   - `init_inputs` (`:2308-2372`) starts `DjLink` if the pref is enabled; failure warns only.
   - `EditingState` gets `djlink: Option<DjLink>` (`:475-523`).
   - **Frame order (normative).** Today `process_pending_cue` runs at `:5865`, *before* the MIDI-clock slot (`:5879-5893`), and `transport.tick` runs after it (`:5900-5902`). A clock correction would therefore reach one grid a frame late, and a backwards snap could re-cross a bar boundary and fire a quantised cue twice (`:1248-1249`). New order in `RedrawRequested`:
     1. external clock drain: MIDI-clock BPM, MTC copy, `DjLink::poll`;
     2. `ClockLock` → `Clock` corrections;
     3. **one** `beats` read → unified quantise gate (`process_pending_cue` + transport quantise);
     4. `transport.tick` (incl. `check_djlink_triggers`);
     5. source poll → `apply_command`;
     6. … `tick_rig` → render (unchanged).

     The MIDI-clock `set_bpm` path moves into step 1 and inherits phase continuity.
   - Moving `process_pending_cue` after the clock drain is part of M0, before any DJ Link code exists.
   - New `UiAction` arms.
7. **`src/ui/action.rs`:** `UiAction::SetDjLinkEnabled(bool)`, `SetDjLinkFollow(FollowMode)`, `SetDjLinkInterface(Option<String>)`. These are session settings, persisted to prefs, not the project.
8. **`src/ui/topbar.rs:322-414`:** the source label shows `(CDJ 2)` from `ClockSource`. **`src/windows/components/binding_picker.rs:14-41`** plus chip labels (`src/ui/primitives.rs:522,551,877`): "DJ Link" entry.
9. **`src/app/prefs.rs`:** `clock.source` (M0), `clock.offset_artnet_ms`, `clock.offset_video_ms` (M2), `djlink.enabled` (default false), `djlink.interface`, `djlink.player_number` (auto: 4 if free, else 7..15 | fixed 1–15), `djlink.follow`.
10. **`Cargo.toml`:**
    - New feature `djlink = ["dep:socket2", "dep:libc"]`.
      - `libc` is already in `Cargo.lock` (0.2.186) as a transitive dependency and becomes direct.
      - It is used for `getifaddrs`: IPv4 for interface pinning (M1) and the AF_LINK `sockaddr_dl` MAC for the keep-alive (M2). socket2 cannot enumerate interfaces, and `if-addrs` gives no MAC.
    - Tier 3 adds `dep:rekordcrate` (`default-features=false`) and `dep:sha1`.
    - Dev-deps `pcap-file`, `etherparse`.
    - **Default-on from M1** (Q4). The runtime pref `djlink.enabled` defaults to false.

### 6.3 Public API sketch

```rust
// src/djlink/mod.rs
pub struct DjLinkConfig { pub interface: Option<String>, pub player: PlayerNumber, pub follow: FollowMode, pub ports: Ports /* test override */ }
pub enum PlayerNumber { Auto /* ≥7 */, Fixed(u8) }
pub enum FollowMode { Master, Deck(u8), Off }
pub struct DjLink { /* threads, rx, stop flag */ }
impl DjLink {
    pub fn start(cfg: DjLinkConfig) -> anyhow::Result<Self>;
    pub fn poll(&mut self, now: Instant, beats_at: impl Fn(Instant) -> f64) -> DjLinkFrame; // non-blocking drain; beats_at = Clock::beats_at (pre-correction)
    pub fn snapshot(&self) -> &DjLinkSnapshot;
    pub fn set_follow(&mut self, f: FollowMode);
}
impl Drop for DjLink { fn drop(&mut self); }                     // stop + join
pub struct DjLinkFrame<'a> { pub events: &'a [DjEvent], pub lock: Option<ClockCorrection> }
pub struct DjLinkSnapshot { pub devices: Vec<Device>, pub decks: [Option<Deck>; 6], pub mixer: Option<Mixer>, pub master: Option<u8>, pub own_number: Option<u8>, pub health: Health }
pub enum DjEvent { DeviceFound(u8), DeviceLost(u8), Beat{player: u8, beat_in_bar: u8, rx: Instant}, MasterChanged(Option<u8>), PlayState{player: u8, playing: bool}, OnAir{player: u8, on: bool}, TrackLoaded{player: u8, track: TrackRef}, Metadata{player: u8, info: Arc<TrackInfo>} /*T2*/, Phrase{player: u8, kind: PhraseKind} /*T3*/ }
pub struct TrackRef { pub src_player: u8, pub slot: Slot, pub kind: TrackType, pub rekordbox_id: u32 }

// src/djlink/clock_lock.rs
pub struct ClockLock { /* gains, last error */ }
pub enum ClockCorrection { SetBpm(f32), Slew{delta_beats: f64}, Snap{beat_in_bar: u8, at: Instant}, Freewheel }
impl ClockLock { pub fn update(&mut self, master: &Deck, beat: Option<(u8, Instant)>, clock_beats_at: impl Fn(Instant) -> f64) -> Option<ClockCorrection>; }

// src/djlink/packet/*
pub fn parse(port: Port, buf: &[u8]) -> Result<Packet, PacketError>;
pub fn keepalive(name: &str, number: u8, mac: [u8;6], ip: Ipv4Addr) -> [u8; 0x36]; // 0x30 fixed 02, 0x35 = 0x64 (as BL/VirtualCdj.java:248-253)
pub fn hello(name: &str) -> Vec<u8>; pub fn claim_stage(n: u8, stage: u8, ..) -> Vec<u8>;  // byte 0x21 copied from BL/VirtualCdj.java:311-345 (CDJ-3000-compatible, DY/startup.adoc:397,414)

// src/djlink/provider.rs
pub trait DjLinkProvider: Send + Sync { fn value(&self, v: DeckValue) -> f32; }
pub fn install(p: Arc<dyn DjLinkProvider>);
pub fn current_value(v: DeckValue) -> f32;                        // 0.0 if none

// src/clock.rs (additions)
impl Clock {
    pub fn beats(&self) -> f64; pub fn beats_at(&self, now: Instant) -> f64;
    pub fn set_bpm_at(&mut self, now: Instant, bpm: f32);          // phase-continuous
    pub fn align_beat_at(&mut self, now: Instant, beat_in_bar: u8, frac: f64); // nearest match, never backwards
    pub fn nudge_phase(&mut self, now: Instant, delta_beats: f64);  // +: step; −: rate slew ≤2 %; beats() monotonic
    pub fn source(&self) -> ClockSource; pub fn set_source(&mut self, s: ClockSource); // operator selection (Q1); only the selected source may write
}

// src/modulators/mod.rs (change)
pub struct TimeSample { pub t: f32, pub bpm: f32, pub beats: f64 }
impl Modulator { pub fn value_at(&self, s: TimeSample) -> f32; }  // replaces value_at(t, bpm)

// src/project/schema.rs (additions)
pub enum DjTrigger { TrackChange{deck: DeckSel}, TrackMatch{deck: DeckSel, rule: TrackMatch} /*T2*/, OnAir{deck: DeckSel}, MasterChange, Phrase{kind: PhraseKind} /*T3*/ }
pub enum DeckSel { Master, Player(u8), Any }
pub enum DeckValue { MasterBpm, MasterPitch, BeatInBar, Playing(DeckSel), OnAir(DeckSel), TrackPosition /*T3*/ }

// Tier 2/3
pub fn dbserver_port(ip: Ipv4Addr, timeout: Duration) -> io::Result<u16>;
pub struct DbClient; impl DbClient { pub fn connect(ip: Ipv4Addr, port: u16, asking: u8, target: u8) -> Result<Self, DbError>; pub fn track_metadata(&mut self, t: &TrackRef) -> Result<TrackInfo, DbError>; pub fn cue_list(&mut self, t: &TrackRef) -> Result<CueList, DbError>; pub fn anlz_tag(&mut self, t: &TrackRef, ext: &str, tag: [u8;4]) -> Result<Vec<u8>, DbError>; }
pub fn nfs_fetch(ip: Ipv4Addr, slot: Slot, path: &str, timeout: Duration) -> Result<Vec<u8>, NfsError>;
pub fn parse_anlz_tag(blob: &[u8]) -> Result<rekordcrate::anlz::Section, AnlzError>; // dbserver 0x2c04 blob = one tagged section (BL/data/AnalysisTagFinder.java:429-434); NOT rekordcrate::anlz::ANLZ (asserts file kind, RC/src/anlz.rs:1307)
pub fn signature(info: &TrackInfo, pwv5: &[u8], grid: &BeatGrid) -> Option<[u8; 20]>;
```

### 6.4 Event / listener model

- beat-link delivers listeners **inline on MAX_PRIORITY receiver threads**. Its docs say listeners "*must* finish quickly" (`BL/BeatListener.java`; `BL/DeviceUpdateListener.java`; `BL/BeatFinder.java` `deliverBeat`).
- rmap does **not** port listener callbacks. Receiver threads parse the packet, stamp it with `Instant::now()` at `recv`, and `try_send` it on `bounded(512)`, dropping and counting when full. This matches `src/controls/osc.rs:139-164`.
- State lives in the frame thread: `DjLink::poll` drains the queue, runs the pure `DjLinkState::apply`, and emits `DjEvent`s for that frame.
  - Deterministic, and replayable from fixtures.
  - No locks on hot state.
  - Every show-critical event fans out to light and projection in the same frame (`specs/roadmap.md:46-48`).
- **Continuous values** go through the snapshot → provider (`OnceLock`) → `Modulator::DjLink`. The `OnceLock` lives for the whole process, so it holds a swappable cell (`RwLock<Option<Arc<..>>>`) and `SetDjLinkEnabled` can turn DJ Link off and on (M3). **Edges** (beat, track change) go through `DjEvent` plus wrapping `*_seq` counters in `DeckContext`, the same model as `onset_seq` (`src/modulators/onset.rs:411-430`).
- Tier 2/3 I/O (TCP, NFS) runs on one `rmap-djl-meta` worker with its own request queue. Results come back as `DjEvent::Metadata` / `Phrase` through the same channel. It never blocks a receiver or the frame (`src/render/CLAUDE.md:38`).

### 6.5 Component diagram

```mermaid
flowchart LR
  subgraph net["LAN (Pro DJ Link)"]
    CDJ["CDJ/XDJ 1–4"]; DJM["DJM (33)"]
  end
  subgraph djl["NEW src/djlink/"]
    R0["rmap-djl-50000 recv"]; R1["rmap-djl-50001 recv"]; R2["rmap-djl-50002 recv"]
    KA["rmap-djl-announce (keep-alive/claim/defend)"]
    Q[["bounded(512) Packet+Instant"]]
    ST["DjLinkState (pure)"]; CL["ClockLock (pure)"]; PV["DjLinkProvider"]
    MW["rmap-djl-meta worker (T2 dbserver / T3 NFS+rekordcrate)"]
  end
  subgraph rmap["EXISTING rmap (changed parts bold)"]
    CLK["**Clock** (beats accumulator)"]; TR["**TransportState** (+djlink triggers)"]
    MOD["**Modulator::DjLink**"]; RIG["tick_rig → **EffectInput** → RigRuntime"]
    PAT["PatternFrame uniform"]; ART["RigArtNet → LightingThread 44 Hz"]
    UI["**ShowSection / topbar / decks browser**"]; MIDI["MIDI clock (sync/)"]
  end
  CDJ -- "bcast 50000/50001" --> R0 & R1
  CDJ -- "unicast 50002 status" --> R2
  DJM --> R1 & R2
  KA -- "keep-alive 50000" --> CDJ
  R0 & R1 & R2 --> Q --> ST
  ST --> CL --> CLK
  ST --> PV --> MOD
  ST -- DjEvent --> TR
  ST -- requests --> MW -- "TCP 1051 / UDP NFS" --> CDJ
  MW -- results --> Q
  MIDI --> CLK
  CLK --> RIG & PAT & TR & MOD
  RIG --> ART
  ST --> UI
```

---

## 7. Networking in Rust

The R options in the brief (Rcpp C sockets, CRAN packages) don't apply: rmap is Rust, and `std::net` already covers UDP and TCP.

| Need | Options | Recommendation |
|---|---|---|
| UDP bind 50000/50001/50002, broadcast | `std::net::UdpSocket` (already used: `src/controls/osc.rs:119-122`; `src/lighting/transport.rs:60-61`) · `socket2` 0.6 (MIT/Apache; `set_broadcast`, `set_reuse_address`, `bind_device_by_index_v4` = `IP_BOUND_IF` on macOS with `features=["all"]`) | **`socket2`**, converted `into()` a std `UdpSocket` for the recv loop. It is needed to pin the interface (multi-NIC duplicates: "causing severe problems", `BL/VirtualCdj.java` `createVirtualCdj`) and to set `SO_REUSEADDR` / `SO_REUSEPORT` so a crashed instance can rebind. |
| Interface choice | beat-link binds 50002 on the interface matching the first device seen (`BL/Util.java` `findMatchingAddress`) | Same, plus a pref override (Q12). Players use 169.254/16 link-local (CAP §NFS). Enumeration uses **`libc::getifaddrs`** (already in `Cargo.lock`): IPv4 addresses in M1, AF_LINK MAC in M2. |
| TCP dbserver | `std::net::TcpStream` with `set_read_timeout(10 s)` (`BL/dbserver/ConnectionManager.java` `DEFAULT_SOCKET_TIMEOUT`) | **std**, on the meta worker; port discovery on 12523 with retry ×4 and back-off (`ConnectionManager`; CHANGELOG 0.5.5) |
| NFSv2 / ONC-RPC | `nfs-v2` family (Apache-2.0, **hard tokio dep**) · `nfs3_client` (v3 only) · `onc-rpc` (framing only, BSD-3) · `serde-xdr` (GPL-3) · usr-ein `prolink-proto` (GPL-3) | **Own minimal client** (~4 RPCs: portmap GETPORT, MNT, LOOKUP, READ) on std `UdpSocket`, hand-written XDR. Paths are UTF-16LE (`CD/src/main/rpc/mount.x:72-77`, `nfs.x:260-277`); one LOOKUP per element (`FileFetcher.java:265-287`); retransmit starting at 250 ms (`:48,159`).<br>**Read size:** 2048 bytes, crate-digger's `DEFAULT_READ_SIZE` (`:41`). Real decks use 8192 (the NFSv2 max) and rely on IP fragmentation, which the kernel reassembles before `recv` (CAP:195-197), so 8192 is also valid. Pick by HIL throughput.<br>**Mountd port:** CAP records 48276 on a CDJ-2000NXS and "the same numbers seen on an XDJ" (CAP:189-190). Whether it is dynamic is `[unverified]`, so always resolve it with portmap GETPORT, as crate-digger does via Remote Tea. |
| Binary parsing | hand-rolled BE readers · `binrw` 0.15 · `nom` 8 · `deku` 0.20 · Kaitai Rust (runtime not on crates.io) | **Hand-rolled** fixed-offset readers for UDP packets and dbserver fields: tiny, zero-dep, every read bounds-checked and returning `Result`. **`rekordcrate`** (binrw) for PDB/ANLZ in Tier 3. |
| PDB/ANLZ | `rekordcrate` (MPL-2.0; PQTZ, PCOB/PCO2, PWAV–PWV7, PSSI + XOR; PDB tables) · own port of `.ksy` | **`rekordcrate`** with `default-features=false` (RC/`Cargo.toml`). Pin a git rev if 0.3.0 lacks needed fixes (Q10). |

Rules:
- Every parser returns `Result`, and none index unchecked, because `release-show` sets `panic=abort`.
- proptest fuzzes every parser (§11).

---

## 8. Concurrency model & latency budget

The brief's R terms (`later`, background R processes) map onto what rmap already does.

**Threads**

| Thread | Role |
|---|---|
| `rmap-djl-50000` | recv keep-alive, claim and defend packets |
| `rmap-djl-50001` | recv beat and on-air packets |
| `rmap-djl-50002` | recv status packets |
| `rmap-djl-announce` | keep-alive every 1.5 s (`BL/VirtualCdj.java:214` default `announceInterval`, range 200–2000 ms); claim sequence on start. Real CDJs hold **2.0026 s** and mixers about 1.5 s (DY/startup.adoc:256-261; CAP:118-120), so device expiry (10 s, `BL/DeviceFinder.java:38`) must not assume 1.5 s |
| `rmap-djl-meta` | Tier 2/3 I/O |

- Each thread has an `AtomicBool` stop flag, a 250 ms read timeout and joins on `Drop`, like OSC (`src/controls/osc.rs:99-106`).
- The recv threads could run at higher priority, following beat-link's `Thread.MAX_PRIORITY` (`BL/BeatFinder.java`). On macOS that would be `pthread_set_qos_class_self_np(USER_INTERACTIVE)` `[unverified: measure first; timestamps make priority mostly irrelevant]`.
- The frame thread never blocks: `try_recv` drain only.
  - Exception: `Drop` joins up to 5 threads × 250 ms read timeout. On `SetDjLinkEnabled(false)` the handle is dropped on a detached helper thread, never on the frame thread. OSC today joins on the frame thread (`src/controls/osc.rs:99-106`); don't copy that.
- Startup is asynchronous. beat-link waits up to 100 s for a first device and ≥4 s for self-assignment (`BL/VirtualCdj.java` `start`, `SELF_ASSIGNMENT_WATCH_PERIOD`). rmap starts in "listening" state and shows claim progress in the UI.

**Latency: why the frame and Art-Net tick don't add to beat error.**
- `ClockLock` corrects *phase* using the **receive timestamp**, not the frame time. It computes the Clock's beat count *at `rx`* via `beats_at(rx)` and compares it with the packet's beat boundary.
- After lock, beat edges come from the Clock's own prediction (`shared::crossed`), so packet transit and frame scheduling only affect *correction*, not *edge timing*.

| Stage | Budget | Source |
|---|---|---|
| CDJ emits beat packet relative to the audible beat | unknown `[unverified: measure in HIL; add operator latency offset ms]` | — |
| LAN + kernel → recv thread stamp | < 1 ms `[unverified]` | — |
| recv → frame drain | ≤ 16.7 ms @60 Hz; **not added to phase** (timestamped) | `src/app.rs:5859` |
| Clock → `tick_rig` → frame | same frame | `src/app.rs:6086-6103` |
| Rig → Art-Net thread tick | ≤ 22.7 ms (44 Hz) | `src/lighting/thread.rs` `TICK_INTERVAL` |
| Projector (display pipeline) | vsync + projector lag, 1–3 frames `[unverified]` | — |

**Targets**
- **Phase error** (Clock beat edge vs beat-packet rx, after lock): ≤ 5 ms RMS, ≤ 15 ms max.
- **Lock time:** ≤ 2 beats after the master starts playing.
- **Output skew:** light vs projection skew stays whatever rmap already has. This spec adds none (same frame).
- **Compensation (Q9, per output type):**
  - `clock.offset_artnet_ms` and `clock.offset_video_ms` shift content sampling: `tick_rig` reads `beats_at(now + artnet)`, and the pattern uniform and Look chain read `beats_at(now + video)`.
  - This compensates Art-Net tick and projector lag separately. Both are set by ear at soundcheck.
  - The quantise gate and transport use un-offset `beats`, so cue timing is unchanged.

**Status cadence**
- Status arrives about every 200 ms (DY/vcdj.adoc). It is used for tempo, flags and beat number, not for edge timing.
- Beat packets arrive only while playing an analysed track (DY/beats.adoc). Between beats, and when the master stops, the Clock **freewheels** at its last BPM. It never stops and never jumps, which is D3's "always valid" (`specs/010-booth-effects.md:95-101`).

---

## 9. Data flow into scenes

| DJ Link datum | Enters rmap as | Existing consumer (unchanged code path) |
|---|---|---|
| Master effective BPM (status 0x92 × pitch 0x8d; beat 0x5a × 0x55) | `Clock::set_bpm_at` (phase-continuous) | rig `EffectInput.bpm`, `Modulator::Bpm`, `PatternFrame.bpm`, top bar ♩ |
| Master beat-in-bar (beat 0x5c / status 0xa6) + rx instant | `Clock::align_beat_at` / `nudge_phase` | `beat_phase`, `bar_phase`, `bar_index`, `shared::crossed`, quantised cues (both grids after M0) |
| Deck flags 0x89 (playing 0x40, master 0x20, sync 0x10, on-air 0x08) | snapshot → `Modulator::DjLink{OnAir/Playing}`; `DjEvent::OnAir/MasterChanged` | any bound param; `DjTrigger::OnAir/MasterChange` → `TransportState::fire_cue` |
| Track loaded (0x28 player, 0x29 slot, 0x2a type, 0x2c id) | `DjEvent::TrackLoaded`; `DeckContext.track_seq` | `DjTrigger::TrackChange` → cue; step effects can reset on `track_seq` change |
| T2 metadata (title/artist/key) | `DjEvent::Metadata` | `DjTrigger::TrackMatch` → cue; UI deck strip |
| T3 beat grid + beat number (status 0xa0) | `position.rs` → `DeckValue::TrackPosition`; downbeat correction for ClockLock | modulators; bar-accurate phase even when beat packets are absent |
| T3 `PSSI` phrase | `DjEvent::Phrase`; `DeckContext.phrase` | `DjTrigger::Phrase` → cue; phrase-aware effects |

The key outcome: **with only M0+M1, every existing show follows the CDJ with no re-authoring**, because rig effects, patterns, `Bpm` modulators and quantise all read `Clock`.

```mermaid
flowchart TD
  B["Beat pkt 50001\nBPM·pitch·beat-in-bar + rx"] --> ST
  S["CDJ status 50002\nflags·beat#·track ref"] --> ST
  M["Mixer status/on-air"] --> ST
  ST["DjLinkState (frame thread)"] -->|master deck| CL["ClockLock"]
  CL -->|SetBpm / Slew / Snap / Freewheel| CLK["Clock.beats()"]
  CLK --> EI["EffectInput beats/beat_phase/bar_phase"] --> RR["RigRuntime.tick"] --> AN["Art-Net 44 Hz → LEDs"]
  CLK --> PF["PatternFrame uniform"] --> GPU["Layer render → projector"]
  CLK --> Q["Quantise (bar_index)"]
  ST -->|DjEvent| TT["TransportState.tick\ncheck_djlink_triggers"] --> CUE["fire_cue → ApplyProjectSnapshot"] --> GPU
  CUE --> RR
  ST -->|snapshot| PV["DjLinkProvider"] --> MOD["Modulator::DjLink"] --> RR & GPU
  ST -->|DeckContext| EI
  MW["meta worker T2/T3"] -->|Metadata / Phrase / BeatGrid| ST
```

---

## 10. Hardware matrix & protocol constraints

| | CDJ-2000NXS | CDJ-2000NXS2 | XDJ-1000 | XDJ-700 |
|---|---|---|---|---|
| Firmware evidence | — | — | — | MAIN v1.15 (`XDJ700.UPD`, Motorola S-records, SuperH LE, μITRON-style RTOS, LZ-compressed body). The decoded image has `Qspt1WmJOL` (0x91d89, 0xc30e9), `PMAP/MNTD/NFS/Portmapd…mountd` (0xb5033), `nfsd daemon` (0x8dad5), `DBSMain` / `…LocalDBSer…` tasks (0x91744, 0x90dff), `PIONEER/rekordbox/export.pdb` (0x917c4), `/ANLZ%04X` (0xb459b), and build path `D:\CDJ\Build_XDJ700\…`. This is **strong evidence for DJ Link, an NFS server and a DB server task. Behaviour is still `[unverified]` until captured** (a portmapper + mountd only make sense on a server). |
| Media slots | SD + USB `[unverified count]`; NFS exports `/B/` (SD), `/C/` (USB) (CAP §NFS) | SD + USB `[unverified count]`; dual-USB on network `[unverified]` | USB `[unverified count]`; no SD documented `[unverified]` | USB `[unverified]` |
| Status packet length | 0x11c on fw 1.44; "length does not tell you the generation" (CAP) | 0x11c or 0x124 by firmware (DY/vcdj.adoc) | **0x11b**, payload length field wrong: size by datagram (DY/vcdj.adoc; beat-link CHANGELOG 0.6.0; `BL/CdjStatus.java:673-681`; `expectedStatusPacketSizes` `{0xd0,0xd4,0x11c,0x124}` at `:621` warns once) | `[unverified]`, capture required |
| P2 byte 0x8b | 7a/7e (DY/vcdj.adoc) | fa/fe (DY/vcdj.adoc) | `[unverified]` | `[unverified]` |
| Settings blocks | 1 (DY/vcdj.adoc) | 1 `[unverified]` | **none** (DY/vcdj.adoc) | `[unverified]` |
| Slip fields 0x94–0x97 | no | yes | yes (DY/vcdj.adoc) | `[unverified]` |
| Beat packets | only while playing an analysed track (DY/beats.adoc:18, generic to CDJs) | same | same | same (firmware has the packet magic; capture to confirm) |
| dbserver | yes, port 1051; asking number 1–4; ≤3 clients (`BL/DeviceFinder.java:58-61,259`; DY/track_metadata.adoc) | same | "reported to work" (beat-link `README.md` §Compatibility); dbserver details `[unverified]` | not in beat-link/dysentery; firmware has a `DBSMain` task `[unverified: capture 12523→1051]` |
| NFSv2 | yes: nfsd 2049, mountd 48276, portmap 111; exports to 169.254/16 (CAP:189-192) | yes `[unverified port values]` | likely: "the same numbers seen on an XDJ", model unstated (CAP:190) | firmware has portmapd/mountd/nfsd `[unverified: capture]` |
| Colour waveforms / ext cues | returned if present on media (older firmware updated to serve them, DY/track_metadata.adoc §Requesting Nxs2…) | native | `[unverified]` | `[unverified]` |
| `PSSI` phrases | depends on the rekordbox export version (6+), not the player (DY/track_metadata.adoc; `CD/…/rekordbox_anlz.ksy:438-476`) | same | same | same |
| Precise position | no (CDJ-3000 only) | no | no | no |

**Player-number constraints**
- **rmap default (Q3a): claim 4 if it is free, else 7..15.**
  - In the usual 2-player booth this gives dbserver a real asking number without borrowing.
  - If a real player later claims 4, rmap **yields** (no defence packet) and re-claims 7+. Borrowing and NFS then take over.
  - For comparison, beat-link defaults to 7..15: `useStandardPlayerNumber` defaults to false (`BL/VirtualCdj.java:137`), and self-assignment tries 7..15 (`:651-661`). Also dysentery's suggestion (DY/vcdj.adoc:13). beat-link `README.md:355-356`'s "default number of 5" is stale, from before the CDJ-3000 took 5 and 6.
- A VirtualCdj sending **keep-alives only** gets status, beats and dbserver rekordbox metadata, beat grid (0x2204) and ANLZ tags (0x2c04) (DY/vcdj.adoc:10-13; beat-link `README.md:280-286`, where status sending is only for tempo-master/sync). The only exception is non-rekordbox tracks on nexus-era players (DY/track_metadata.adoc:537), which are out of scope.
- On ≥7, rmap gets status and beats. dbserver then needs a borrowed idle real 1–4 that is not loading from the target (`BL/dbserver/ConnectionManager.java` `chooseAskingPlayerNumber`).
- Two further asking-number branches (`BL/dbserver/ConnectionManager.java:439-462`):
  - own number >4 and the target is not metadata-limited (CDJ-3000/XDJ-AZ by name, `BL/DeviceFinder.java:534-535`) → ask as the target's own number;
  - target >15 (a rekordbox laptop) → use our own number even if ≥7. That is why the collection slot works with an auto number.
  - Limitation is decided by device **name**, so XDJ-700/1000 count as limited.
- With **4 real players** there is nothing idle to borrow, so use NFS (DY/missing.adoc §four-players).
- With **1 real player**, the only candidate would be the target itself, so there is nothing to borrow either. Use fixed 1–4 or NFS.
- Using a **fixed 1–4** takes a slot a real player might need. Collisions are defended with type 0x08; beat-link stops if its held number is contested (`BL/VirtualCdj.java` `handleSpecialAnnouncementPacket`).
- Keep-alive byte 0x35 = 0x64, and hello/claim byte **0x21** also uses the CDJ-3000-compatible values (DY/startup.adoc:397,414,433-450). Copy beat-link's templates (`BL/VirtualCdj.java:248-253,311-345`). beat-link sends these on every network, which is the only evidence they're harmless on Nexus. CAP had no announcing virtual CDJ (CAP:230), so this is `[unverified on our models]`; H1 checks it.

**dbserver vs NFS**

| | dbserver (T2) | NFS (T3) |
|---|---|---|
| Needs player number 1–4 | yes (own or borrowed) | no (stateless; exports to the whole subnet, CAP) |
| Client limit | 3 per player (pre-3000) | none documented |
| Granularity | per track, per field | whole `export.pdb` (MBs) plus ANLZ per track |
| Unanalysed/CD tracks | 0x2202 (needs status sending for reliability, DY/track_metadata.adoc TIP; out of scope) | no |
| rekordbox laptop "collection" slot | yes, the only route (`BL/data/CrateDigger.java:281-340` skips COLLECTION) | no |
| Latency to first data | low | first media: seconds `[unverified]`, then cached |

**rekordbox-only data**
- Beat packets, beat grids, cues, waveforms and phrases exist only for rekordbox-analysed tracks.
- Status track type 0x2a: 1 = rekordbox, 2 = unanalysed, 5 = CD, 6 = streaming (DY/vcdj.adoc:293-300).
- On-air (type 0x03, port 50001) has a six-channel variant of 0x35 bytes (DJM-V10) as well as the 0x2d one (DY/mixer_integration.adoc:38-63; `BL/BeatFinder.java:205-207`). The parser accepts both.
- For non-rekordbox tracks rmap freewheels and shows "no grid".

**Mixed setups**
- The parser accepts any status length ≥0xcc (`BL/CdjStatus.java` `MINIMUM_PACKET_SIZE`) and dispatches on the datagram length, so any mix of the four models is fine at the packet level.
- Model-specific branching uses only the device name from the keep-alive at 0x0c (`BL/DeviceAnnouncement.java`).
- Pre-nexus players leave the flags byte at 0 (DY/vcdj.adoc). They are not targets, but they get the `isPlaying` fallback via P1 (`BL/CdjStatus.java`).

---

## 11. Testing strategy

**Fixtures**
- Location: `tests/fixtures/djlink/<model>/<scenario>.pcap`. The extension is not `.rmap.json`, so the gitignore doesn't catch it (`CLAUDE.md` §Gitignore).
- Captured by Arne on the real rig: a passive capture plus one with rmap announcing.
- Scenarios per model:
  - boot/claim
  - idle
  - play/pause
  - pitch sweep
  - master handoff
  - track load (USB, SD)
  - on-air via DJM
  - media eject
  - 4-player (NFS-only)
- dysentery's CDJ-2000NXS captures are **vendored** (Q11) under `tests/fixtures/djlink/dysentery/`, with their EPL-1.0 `LICENSE` and a README. They are test data only; shipped code never reads them.

**Unit tests (inline `#[cfg(test)]`)**
- One golden decode per packet type per model, asserting every field in §9.
- proptest `parse(arbitrary bytes)` never panics and never reads out of bounds. Precedent: `proptest-regressions/`.
- Builders: the keep-alive and claim bytes round-trip through our own parser and match beat-link's templates byte-for-byte, **including byte 0x21 of hello/claim and 0x35 of the keep-alive** (`BL/VirtualCdj.java:248-253,311-345`).
- `DjLinkState` replay: a pcap goes through `pcap-file` + `etherparse` → `(Instant, port, payload)` → `apply`, and the test asserts the `DjEvent` sequence (master changes, track loads, expiry after 10 s of silence).
- `ClockLock`: synthetic beat trains with jitter (±3 ms), tempo ramps (pitch ±8 %), master handoff, dropout → freewheel. Assert the §8 targets.
- T2: dbserver codec golden messages (blob omitted after a zero number arg, `BL/dbserver/Message.java` `read`; multi-message segments). Asking-number choice table.
- T3: XDR/RPC golden frames; UTF-16LE paths; `rekordcrate` over a sample USB export (a track row, PQTZ, PSSI unmask); signature vs a beat-link-computed value for the same track `[needs one reference run of beat-link offline — Q2]`.

**Loopback integration** (`tests/djlink_wire.rs`)
- Configurable `Ports` bind `127.0.0.1:0` and replay pcap payloads over UDP. Assert snapshot and Clock. Pattern: `tests/rig_blackout.rs:195,260,321`.
- No real broadcast in CI, and no packets on the LAN (brief constraint).

**Regression tests for changed existing code (M0 gate)**
- `Clock`:
  - `set_bpm_at` keeps `beats()` continuous at the change instant, including while paused and with speed ≠1.
  - `tap_at` lands beat 1 on the bar **via `beats()`**, and `elapsed()` no longer moves back. The rewritten tests are `src/clock.rs:493-530` and `tap_tempo_still_re_anchors_at_speed_two`.
  - `elapsed()` is unchanged by BPM changes.
  - `for_test` / `set_elapsed` keep `beats == elapsed × bpm / 60`.
  - `nudge_phase`: a positive delta steps forward; a negative delta slews, and `beats()` is monotonic over every frame (proptest over random nudge sequences).
  - `align_beat_at` snaps to the nearest matching beat and never moves backwards.
  - `beats_at(t)` for `t` before the last re-anchor returns the value on the previous segment.
- The MIDI-clock path, as an **automated** test: the block is extracted into a function, and slow tempo drift produces no phase discontinuity.
- **Phase-site guard:** a source-scan test fails if a `t × bpm / 60`-style phase derivation appears outside `clock.rs` and the duration allow-list (§6.2 item 2).
- **Effect continuity:** `RigRuntime` drives `chase`, `gradient`, `breathe` and a `crossed`-based booth effect across a `set_bpm_at` step, and each output stays continuous, with no double or missed edge.
- **Frame order:** a quantised cue armed across a `Snap` / nudge fires exactly once, and `process_pending_cue` and transport quantise agree on the same frame.
- `shared::crossed` / `crossings`: edge counts are identical to today's for constant BPM (golden), and there are no double or missed edges across a BPM step.
- Transport: `bpm_quantize` and `quantize_bars` fire on the same boundary. `beat_elapsed_s` removal: the proptest in `src/transport/mod.rs` is updated.
- Goldens: `tests/booth_golden.rs`, `tests/pattern_golden.rs`, `tests/headless_gpu.rs` pass unchanged at constant BPM. This proves only that `phase.rs` / `gpu.rs` are value-identical. The booth goldens build `EffectInput` by hand (`tests/booth_golden.rs:174-190`) and never touch `Clock`. Necessary, **not sufficient**: the guard and continuity tests above cover the rest.
- Schema v20→v21 migration: demo projects in `assets/demos/` load, and cue snapshots are stamped (`src/project/CLAUDE.md:64-69`).
- `tests/perf_frame_budget.rs`: no regression with `djlink` enabled and a replayed 4-deck stream.

**Hardware-in-the-loop checklist**
- This becomes an addendum to `docs/show-day-checklist.md`, in a later task. This spec only lists it.

| # | Setup | Check |
|---|---|---|
| H1 | Each model alone (NXS, NXS2, XDJ-1000, XDJ-700) + Mac, switch | discovered with the correct name and number; status received; flags correct for play/pause/cue |
| H2 | Each model alone | beat lock ≤2 beats; phase error by ear + Art-Net LED vs audio click; pitch ±8 % sweep with no bar jump |
| H3 | 2× NXS2 + XDJ-1000 + XDJ-700 + DJM | master handoff (sync button) moves the Clock with no bar jump; on-air follows faders |
| H4 | 4 real players | rmap claims ≥7 without collision; T2 reports "no free asking number"; T3 NFS metadata works |
| H5 | 1 player + rmap fixed at 2 | dbserver metadata works; collision defence if a player boots as 2 |
| H6 | USB and SD on NXS/NXS2; `.PIONEER` HFS+ stick (`BL/data/CrateDigger.java:190-203`) | T3 fetch works |
| H7 | Pull the Ethernet from the master mid-song | freewheel, device expiry after ~10 s, re-lock when it returns |
| H8 | Wi-Fi + Ethernet both up | pinned interface, no duplicate packets |
| H9 | `release-show` build, 2 h soak | no panic/abort, frame p99 ≤16.6 ms, `pmset` assertion held |
| H10 | macOS firewall on | first-run prompt documented; rmap still receives unicast status |

---

## 12. Licensing

These are facts, not legal advice. **Decided 2026-09-27 (Q2): L1, clean-room.**

**rmap**
- rmap is licensed `MIT OR Apache-2.0` (`Cargo.toml:7`).

**beat-link and electro**
- Both are EPL-2.0 with the Exhibit A secondary-licence notice unfilled, so no Secondary License is granted (beat-link `LICENSE.md`, `README.md` §Licenses; electro `LICENSE.md`).
- beat-link's `pom.xml` still says EPL-1.0, which is inconsistent.
- EPL-2.0 "Modified Works" includes "any new file in Source Code form that contains any contents of the Program" (§1). EPL FAQ 5.3: copying with revisions is derivative; 100 % own code is not; in-between cases need counsel.
- ⇒ A **line-by-line Rust translation** of beat-link would make those files EPL-2.0. MIT/Apache can't be applied to them, and their source must be offered under EPL (§3.2).
- The combined binary may ship under another licence only if §3.1(b) conditions hold.
- EPL without a Secondary License is **incompatible with GPL** (EPL FAQ 4.27), so no GPL crates can be mixed in either.

**crate-digger**
- LICENSE and README declare Secondary Licenses "MPL-2.0 or LGPL-3" (`CD/LICENSE:7-12`; `CD/README.adoc:306-311`).
- Its `.ksy` files carry `license: EPL-2.0 OR MPL-2.0 OR LGPL-3.0-only` (`rekordbox_pdb.ksy:7`, `rekordbox_anlz.ksy:8`).
- Caveat: its LICENSE edits the EPL definition of Secondary License (GPL "3.0" vs the official "2.0"), and EPL FAQ 2.12 allows only GPL-2.0+ as Secondary License. The SPDX `OR` reads as a plain tri-licence. Counsel should confirm.

**dysentery**
- The protocol docs (the main source for a clean-room implementation) are EPL-1.0 (`dysentery/LICENSE`).
- Implementing from *facts* described in docs is generally not copying the code `[unverified legal position]`.

**Dependencies**

| Crate | Licence | Effect |
|---|---|---|
| `rekordcrate` | MPL-2.0 | File-level copyleft on its own files only; the Larger Work ships under our terms (MPL §3.3). OK as an unmodified dependency. |
| `socket2`, `binrw`, `pcap-file`, `etherparse` | MIT/Apache | No issue. |
| usr-ein `prolink*`, `serde-xdr` | GPL-3.0 | Would force the combined work to GPL-3.0. **Excluded.** Don't copy their code either. |
| `prodjlink-rs` | MIT | Compatible, but immature (0.2.0, 2026-05; ~100 downloads). Reference only. |

**Options for Arne**

| | Route | rmap licence impact |
|---|---|---|
| **L1** (**decided**) | Clean-room implementation from dysentery protocol docs + own captures; beat-link used only as behavioural reference (state-machine semantics, not code). `rekordcrate` for PDB/ANLZ. | Stays `MIT OR Apache-2.0`. Keep an implementation log citing docs, not Java. |
| **L2** | Faithful translation of beat-link files into `src/djlink/` under EPL-2.0 | Those files are EPL-2.0 with per-file headers; rmap becomes mixed-licence, with an EPL source-availability duty. Only acceptable if rmap is or will be source-available anyway. |
| **L3** | Relicense rmap wholesale to EPL-2.0 | Simplest legally for L2; changes the project's licence. |

"Full native port" in the brief is satisfied by L1: native Rust, no JVM, same feature set, derived from the protocol rather than the Java.

**Clean-room rules for implementers (L1)**
- Write code from the protocol docs (DY/, CAP, crate-digger `.ksy` / `.x` and `doc/`), from our own captures and from `rekordcrate`'s API. Never from beat-link, electro or GPL crates (usr-ein `prolink*`).
- beat-link may be consulted only for **behaviour**: timings, state-machine rules, which request to send. That is how this spec cites it. Do not copy or transliterate its Java: no line-by-line ports, no copied structure or identifiers beyond protocol names.
- Every `src/djlink/` file header cites the doc sections it implements. Each PR notes its sources in the implementation log `specs/011-pro-dj-link-sources.md`, which is created in T1.1.
- Packet templates (keep-alive, hello, claim) are rebuilt from the documented byte tables (DY/startup.adoc). The §11 byte-for-byte test against beat-link's output is a **test oracle** only: compare the bytes; don't copy the arrays.
- This is not legal advice; counsel may still review before a public release.

---

## 13. Decisions & risks

All questions were answered on 2026-09-26/27. **Nothing blocks M0–M2.**

| # | Topic | Decision | Affects |
|---|---|---|---|
| Q1 | Spec 010 non-goal | **Amend 010.** DJ Link drives the one clock. The operator **selects one clock source**: Internal (tap / keyboard / OSC), DJ Link or MIDI clock, extensible to later sources. | §6.2 item 1, T0.9, T0.10 |
| Q1a | Where the source choice lives | **Session pref** `clock.source` in `rmap.toml`, not the project. The selector **lands in M0** (Internal, MIDI clock); DJ Link joins in M2. Behaviour change: MIDI clock no longer overrides by just being present. | T0.10 |
| Q1b | Selected source goes silent | **Freewheel and stay selected.** Keep the last BPM and phase, show a warning chip, re-lock automatically when the source returns. Never switch source on its own. | §8, T2.6 |
| Q2 | Licence | **L1, clean-room.** rmap stays `MIT OR Apache-2.0` (§12). | all `src/djlink/` |
| Q3 | Show network | Virtual player: keep-alives only, never commands. | §10 |
| Q3a | rmap's player number | **Auto: claim 4 if free, else 7..15.** If a real player later claims 4, rmap **yields** (does not defend) and re-claims 7+. A fixed number stays a pref override. | §10, T2.3 |
| Q4 | `djlink` cargo feature | **Default-on from M1** (like the other inputs, 007-T0.4). The runtime pref `djlink.enabled` defaults to **off**. | T1.1 |
| Q5 | XDJ-700 | Arne owns or can borrow one, so it is captured in T1.0 / T2.10. | §10, T6.1 |
| Q6 | Follow mode | **Tempo master, with freewheel on stop.** A tap while an external source is selected is **ignored, with a toast** ("Clock locked to CDJ n" / "…MIDI clock"). | T2.7 |
| Q7 | Track key for cue triggers | **Both, signature preferred.** Store title + artist now (T2); add the signature in M5 and match on it when present. | T3.2, T4.5, T5.6 |
| Q8 | Clock refactor | **Accept the full M0 refactor.** | M0 |
| Q9 | Latency compensation | **Per output type.** The prefs `clock.offset_artnet_ms` and `clock.offset_video_ms` shift *content sampling* (`beats_at(now + offset)`) for the rig and render paths. The quantise gate uses the un-offset `beats`. | §8, T2.6 |
| Q10 | `rekordcrate` | **Pinned git rev** of main (reviewed), `default-features = false`. | T5.3 |
| Q11 | dysentery captures | **Vendor them** under `tests/fixtures/djlink/dysentery/` with their EPL-1.0 `LICENSE` and a README. They are test data only, never read by shipped code. Own captures are still needed for every other model. | T1.0 |
| Q12 | Interface | **Auto.** First interface a device is seen on, 169.254/16 preferred, with a pref override. | T1.7 |
| Q13 | Mixer | **Usually an Allen & Heath Xone:43/93, which is not on Pro DJ Link**, so most gigs have no mixer status and no on-air flags. There is sometimes a Pioneer DJM-900 (NXS vs NXS2 `[unverified]`, to capture). On-air triggers are best-effort. | §9, T3.2 |
| Q14 | rekordbox laptop | Not part of the usual booth, so the laptop "collection" path in M4 is **deprioritised** (kept, not tested in HIL). | M4 |

**Typical booth (from Q13):**
- **2 players of one model:** 2× XDJ-700, 2× XDJ-1000 or 2× CDJ-2000NXS, on a switch together with the Mac.
- rmap usually claims player **4** (Q3a), so dbserver is reliable. The 4-player / NFS case is rare but kept.
- Mixed-model setups (H3) are less common. They stay in the HIL matrix because the brief requires them.

**Risks**
- **R1.** macOS firewall or Local Network privacy prompt blocks unicast status on first run (`[unverified]` for a non-sandboxed binary) → H10 plus an onboarding hint.
- **R2.** Multiple interfaces produce duplicate packets and a double-counted beat (`BL/VirtualCdj.java` warning) → interface pinning.
- **R3.** Number collisions with a late-booting player → defence plus auto re-claim, surfaced in the UI.
- **R4.** The Clock refactor changes values subtly, and a phase site left on `t×bpm/60` drifts silently after the first tempo change → phase-site guard + continuity tests + goldens (§11). Goldens alone can't catch it.
- **R5.** CDJ beat-packet timing relative to the audible beat is unknown → operator offset, measured in HIL.
- **R6.** Parser panic in `release-show` means abort mid-show → Result-only parsers plus proptest; `panic_restore` doesn't cover recv threads, which must catch and log.

---

## 14. Milestones

Task IDs `011-T<m>.<n>`. Each milestone lands green on `make ci`.

**M0: Clock phase continuity (refactor, no networking).** Decided: Q1, Q8.
- Tasks:
  - `Clock` beats accumulator, `set_bpm_at`, `align_beat_at`, `nudge_phase`, one-deep anchor history, `ClockSource` enum; `tap_at` on beats; test constructors keep the invariant (§6.2 item 1)
  - migrate all 11 phase call sites (§6.2 item 2), including both `Modulator::Bpm` paths via `TimeSample` and `PatternFrame.beats`
  - `EffectInput.beats` / `prev_beats` (f64); `EffectSlot.prev_beats` stored; hand-built harnesses updated
  - `shared::phase` helpers on beats
  - transport `tick(.., beats, ..)` with `last_beats` floor-crossing (drop `beat_elapsed_s`); unified quantise helper
  - **frame order** (§6.2 item 6): external clock drain → corrections → unified quantise → transport → sources; MIDI-clock block extracted into a function and moved into step 1, using `set_bpm_at`
  - phase-site guard test
  - **clock source selector** (Q1): `clock.source` pref (Internal, MidiClock); only the selected source writes to the Clock; top-bar picker
  - amend `specs/009-clock-time-decision.md` and `specs/010-booth-effects.md` non-goal
  - fix the stale `CLAUDE.md:97` note in a separate docs task
- Acceptance:
  - all goldens unchanged at constant BPM
  - all M0 regression tests in §11 pass: Clock semantics, the guard, effect continuity, frame order, and the automated MIDI-clock drift test
  - both quantise grids fire on the same frame
  - `perf_frame_budget` unchanged

**M1: packets + passive discovery/beats.** No open blockers (Q2 = clean-room, Q12 = auto).
- Tasks:
  - **`011-T1.0`: capture pcaps** (Arne, on hardware) for at least one model, passive, following the §11 scenario list. The per-model golden rows are gated on which captures exist; the XDJ-700 stays `[unverified]` until Q5
  - `011-T1.1`: create `specs/011-pro-dj-link-sources.md` (clean-room source log, §12)
  - `packet/*` parsers and builders, written from DY/ byte tables
  - `net.rs` (socket2, `libc::getifaddrs` IPv4, interface pinning, `Instant` stamp after `recv_from`)
  - `devices.rs`
  - 50000/50001 receivers
  - `DjLinkState` for devices and beats
  - Diagnostics rows in `ShowSection`
  - `djlink` feature (default off, Q4) and prefs
- Acceptance:
  - golden decodes for every model captured in T1.0
  - proptest shows no panics
  - loopback replay test passes
  - on hardware, the device list is correct for H1 with rmap sending nothing

**M2: VirtualCdj + status + ClockLock (MVP complete).** Decided: Q6, Q3a, Q9.
- Tasks:
  - claim, keep-alive, defend (builders byte-identical to beat-link templates incl. 0x21 / 0x35)
  - MAC via `getifaddrs` AF_LINK
  - `DjLink::poll(now, beats_at)` + `ClockLock` evaluated before the frame's correction
  - tap ignored + toast while an external source is selected (Q6)
  - 50002 receiver
  - CDJ/mixer status
  - master tracking
  - `ClockLock`
  - top bar `(CDJ n)` source
  - `DeckContext` in `EffectInput`
- Acceptance:
  - H1–H3, H7, H8 pass
  - lock ≤2 beats
  - phase error ≤5 ms RMS / ≤15 ms max vs rx stamps (logged)
  - handoff causes no bar jump
  - freewheel on dropout
  - existing shows follow with no project change

**M3: scene integration.** Decided: Q7.
- Tasks:
  - `Modulator::DjLink` plus provider and picker entry
  - `Cue.djlink_trigger` (TrackChange, OnAir, MasterChange)
  - schema v21 + migrate
  - `check_djlink_triggers`
  - `track_seq` / `*_seq` counters
- Acceptance:
  - v20 demos migrate
  - trigger → cue fires in the same frame as the status event (test)
  - undo/redo of the trigger field
  - `applies` matrix tests updated if a new `Selection` is added

**M4: Tier 2 dbserver.** Q14: laptop path deprioritised.
- Tasks:
  - codec
  - port discovery with retry
  - asking-number choice
  - meta worker plus LRU cache
  - `TrackMatch` trigger
  - decks browser section
- Acceptance:
  - H5 passes
  - H4 reports "no asking number" cleanly, with no hang
  - metadata arrives ≤1 s after track load `[target; unverified achievable]`
  - no frame stalls

**M5: Tier 3 NFS + analysis.** Decided: Q10, Q11.
- Tasks:
  - XDR/RPC/portmap/mount/NFSv2 fetch
  - `rekordcrate` library cache per (player, slot)
  - beat grid → `position.rs`
  - `PSSI` → `Phrase` trigger
  - signature
  - optional waveform in the decks strip
- Acceptance:
  - H4 and H6 pass
  - phrase trigger fires on the correct bar for a rekordbox 6 export
  - signature equals the beat-link reference value for 3 tracks

**M6: HIL matrix + show-day docs.**
- Tasks:
  - run H1–H10 on all four models, including mixed setups
  - add a DJ Link section to `docs/show-day-checklist.md`
  - `specs/keyboard-accelerators.md` regenerated if bindings are added
- Acceptance:
  - the checklist is signed off
  - XDJ-700 rows turn from `[unverified]` into verified, or are recorded as unsupported
