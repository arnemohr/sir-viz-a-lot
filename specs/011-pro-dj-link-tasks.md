# 011 — Pro DJ Link input: task tracker

Companion to `011-pro-dj-link.md` (rev 2). One commit per task: `011-T<milestone>.<n>: <title>`.

**Conventions**
- `S` / `M` / `L` is a size estimate, not a model.
- Every task keeps these green: `make ci`, `cargo check --no-default-features --all-targets` and, from T1.1 on, `cargo check --features djlink --all-targets`.
- Run **`rustfmt --edition 2024 <file>`** on touched files only. The tree carries uncommitted work.

**Clean-room (spec §12, Q2 = L1).**
- `src/djlink/` code is written from DY/ / CAP / crate-digger docs and specs, our own captures, and `rekordcrate`'s API.
- beat-link is consulted for **behaviour only**. Never copy or transliterate its code.
- Every task that touches `src/djlink/` appends its sources to `011-pro-dj-link-sources.md`.

**Gate:** cleared 2026-09-27. All spec §13 questions are decided; see the decision table there. Nothing blocks M0–M2.

**Booth profile (Q13):**
- Usually an Allen & Heath Xone:43/93 (**not on Pro DJ Link**) with 2 players of one model: XDJ-700, XDJ-1000 or CDJ-2000NXS.
- Sometimes a DJM-900.
- rmap usually claims player 4.

**Status 2026-09-27:** everything that can be built and verified without
Pioneer hardware is **done** on branch `011-pro-dj-link` (commits `b8c300f` →
`74827f2` + docs): M0–M5 code, UI, schema v21, docs. `make ci` green —
**2898 tests** (baseline before 011: 2740), clippy `-D warnings` clean,
`--no-default-features` builds, GPU goldens green. Real-data verification
used the vendored dysentery CDJ-2000nexus captures: the claim sequence, Link
load/play, a **0.96 ms rms** clock lock on real beat timing, the dbserver codec
over a full LINK browse, and `export.pdb` rebuilt byte-exact from an NFS pull
(692 tracks / 329 artists).

**Open — hardware-gated (Arne):** T1.0b own captures (XDJ-700 first),
T1.12 / T2.10 / T4.7 / T5.7 / T6.1 hardware-in-the-loop runs (H1–H10), T6.3
the default of `djlink.enabled` after HIL. The one pre-existing failure,
`perf_canvas_tap_overhead_strict` (GPU p50 ≈ 524 µs vs a 150 µs budget), fails
identically on the tree before 011 and is unrelated.

**Deviations** (details in `011-pro-dj-link-sources.md`): `libc` instead of
`socket2`; an own total PDB reader instead of `rekordcrate` (panic-abort
safety); own SHA-1; `Clock::align_beat_at` dropped (ClockLock does lock-in);
`EffectInput.beats` NaN sentinel for stills instead of a debug-assert.

## M0 — Clock phase continuity (spec §6.2 items 1–4, 6; no networking)

Order: T0.1 → T0.2 ∥ T0.3 → T0.4 ∥ T0.5 → T0.6 → T0.7 → T0.10 → T0.8 → T0.9.

- [x] **011-T0.1 (M)** `Clock` beats accumulator.
  - `anchor_beats` is re-anchored with `anchor_musical`.
  - Add `beats()` / `beats_at()`, with a one-deep previous-segment history for `t < anchor_wall`.
  - Add `set_bpm_at(now, bpm)`, phase-continuous; `set_bpm` delegates to it.
  - Add the `ClockSource` enum; T0.10 wires up the selection.
  - `for_test` / `set_elapsed` maintain `beats == elapsed × bpm/60`.
  - *Accept:*
    - `beats()` is continuous across a BPM step: running, paused, and at speed 0.5× and 2×;
    - `elapsed()` is unaffected by BPM changes;
    - `beats_at` before the re-anchor returns the old segment's value;
    - all existing `src/clock.rs` tests pass, except the tap ones rewritten in T0.2.
- [x] **011-T0.2 (S)** `tap_at` snaps `anchor_beats` down to the last bar and no longer moves `t_secs` back (`src/clock.rs:329-335`).
  - Rewrite `src/clock.rs:493-530` and 009's `tap_tempo_still_re_anchors_at_speed_two` to assert on `beats()`.
  - *Accept:*
    - a tap lands beat 1 via `beats()`;
    - `elapsed()` is monotonic across taps;
    - paused taps update BPM only.
- [x] **011-T0.3 (M)** `nudge_phase(now, δ)` and `align_beat_at(now, beat_in_bar, frac)`.
  - `nudge_phase`: a positive δ is a step; a negative δ becomes a rate slew of ≤2 %.
  - `align_beat_at`: snaps to the nearest matching beat and never moves backwards.
  - *Accept:*
    - proptest: over random nudge/align sequences, `beats()` never decreases frame to frame;
    - a negative δ is fully absorbed within `|δ| / 0.02` beats.
- [x] **011-T0.4 (M)** `Modulator::Bpm` on beats.
  - Replace `value_at(t, bpm)` with `value_at(TimeSample{t, bpm, beats})`, on both production paths: `src/render/patterns/manifest.rs:82` and `src/modulators/mod.rs:125,159`, which feed the Look chain.
  - `PatternFrame` gains `beats`. `gpu.rs:112` (beat/bar phase) and `:126` (`bar_index` → `prelude.wgsl:226`) read it. The uniform *layout* is unchanged.
  - *Accept:*
    - `pattern_golden` and `headless_gpu` goldens are unchanged at constant BPM;
    - a `Bpm` modulator is continuous across `set_bpm_at`.
- [x] **011-T0.5 (M)** `EffectInput.beats` / `prev_beats` (f64).
  - `EffectSlot.prev_beats` is **stored**, set next to `prev_t` at `src/rig/runtime.rs:827` and seeded `= beats` on a fresh slot.
  - Move `shared/phase.rs:42,64,72` onto beats, plus `chase.rs:94`, `gradient.rs:87-88`, `breathe.rs:96-97` and `tick_rig` (`src/app.rs:891`).
  - Update `STILL`, the hand-built harnesses (`tests/booth_golden.rs:174-190`) and the inspector preview (`src/ui/inspector/content.rs:541`).
  - *Accept:*
    - `booth_golden` is unchanged at constant BPM;
    - a `RigRuntime` test drives `chase`, `gradient`, `breathe` and one `crossed`-based booth effect across a `set_bpm_at` step: continuous output, no double or missed edge.
- [x] **011-T0.6 (M)** Transport on beats.
  - `tick(delta_s, beats, cues)` with `last_beats`, and a floor-crossing `check_quantize_boundary`. Drop `beat_elapsed_s` (`src/transport/mod.rs:160,269-298`).
  - One shared quantise helper, also used by `process_pending_cue` (`src/app.rs:1198,1231-1280`).
  - Update the transport proptest.
  - *Accept:*
    - `bpm_quantize` and `quantize_bars` fire on the same frame for the same boundary;
    - there is no one-frame window.
- [x] **011-T0.7 (M)** Frame order (spec §6.2 item 6).
  - Extract the MIDI-clock block (`src/app.rs:5879-5893`) into a function that uses `set_bpm_at`.
  - Reorder `RedrawRequested`:
    1. external clock drain;
    2. corrections;
    3. one `beats` read → unified quantise;
    4. `transport.tick`;
    5. sources;
    6. … (rest unchanged).
  - *Accept:*
    - automated test: MIDI-clock drift causes no phase discontinuity;
    - a quantised cue armed across a snap or nudge fires exactly once;
    - `perf_frame_budget` is unchanged.
- [x] **011-T0.10 (M)** Clock source selector (Q1).
  - `ClockSource{Internal, MidiClock}` (DJ Link is added in T2.8) as a session pref `clock.source` in `rmap.toml`, default Internal.
  - Only the selected source writes BPM or phase to the Clock. Others are drained, ignored, and still shown in Diagnostics.
  - A tap while an external source is selected is ignored, with a toast (Q6).
  - Selected source silent → freewheel, stay selected, warning chip, auto re-lock (Q1b).
  - A top-bar source picker next to `♩{bpm}` (`src/ui/topbar.rs:322-414`), plus `UiAction::SetClockSource`.
  - *Accept:*
    - MIDI clock present but Internal selected → the BPM is not overridden (**behaviour change vs today**, noted in CHANGELOG);
    - MIDI clock selected and then stopped → freewheel, then re-lock;
    - the pref survives a restart;
    - a test per rule.
- [x] **011-T0.8 (S)** Phase-site guard: a source-scan test fails if a `t×bpm/60`-style phase derivation appears in `src/` outside `clock.rs`.
  - Allow-list: `booth/{pump,riser,director,strokes}.rs` durations and `src/lighting/chase.rs:144`.
  - *Accept:* the guard fails on a planted `input.t_secs * bpm / 60.0` and passes on the tree.
- [x] **011-T0.9 (S)** Docs.
  - Amend `specs/009-clock-time-decision.md`: the clock has a beats accumulator, MIDI clock is phase-continuous, and tap no longer moves `t_secs`.
  - Amend `specs/010-booth-effects.md:715-716`: DJ-Link drives the one grid → spec 011.
  - `src/rig/CLAUDE.md`: phase comes from `beats` / `prev_beats`, never `t_secs × bpm`.
  - Fix the stale `CLAUDE.md:97` `InputState` line.
  - *Accept:* the docs match the code; there are no references to `beat_elapsed_s`.

## M1 — packets + passive discovery/beats (spec §6.1, §7; rmap sends nothing)

Order: T1.0 ∥ T1.1 → T1.2 ∥ T1.3 → T1.4 → T1.5 → T1.6 → T1.7 → T1.8 ∥ T1.9 → T1.10 → T1.11.
T1.0 can run in parallel with M0.

- [ ] **011-T1.0 (M, hardware, Arne)** Fixtures. **(a) done** — five dysentery sessions vendored with LICENSE + README (`tests/fixtures/djlink/`); **(b) open.**
  - **(a)** Vendor the dysentery CDJ-2000NXS captures into `tests/fixtures/djlink/dysentery/`, with their EPL-1.0 `LICENSE` and a README noting "test data only" (Q11).
  - **(b)** Own passive pcaps into `tests/fixtures/djlink/<model>/<scenario>.pcap` for **XDJ-700** (Q5), **XDJ-1000** and CDJ-2000NXS, each a 2-player pair on a switch.
    - Scenarios (spec §11): boot, idle, play/pause, pitch sweep, handoff, track load; on-air only when the DJM-900 is available.
    - Status packets are only visible with a mirror port or hub. Otherwise they come in M2.
  - *Accept:* (a) is done; (b) has at least one model; a README lists model, firmware (and DJM-900 variant if used) and scenario per file.
- [x] **011-T1.1 (S)** Skeleton.
  - `specs/011-pro-dj-link-sources.md` (the clean-room log).
  - `src/djlink/mod.rs` behind `#[cfg(feature = "djlink")]` in `src/lib.rs`.
  - `Cargo.toml`: feature `djlink = ["dep:socket2", "dep:libc"]`, **in `default`** (Q4); dev-deps `pcap-file` and `etherparse`. The runtime pref `djlink.enabled` defaults to false.
  - *Accept:* builds with and without the feature; the log exists with a template row.
- [x] **011-T1.2 (M)** `packet/header.rs` + `keepalive.rs`: magic, type at 0x0a, keep-alive parse (name 0x0c, D 0x24, MAC 0x26, IP 0x2c, 0x34 kind, 0x35), defend (type 0x08) parse. All `Result`, no indexing without bounds checks.
  - *Accept:* golden decode per T1.0 capture; malformed lengths are rejected.
- [x] **011-T1.3 (M)** `packet/beat.rs` + `on_air.rs`.
  - Beat: 0x60 bytes; pitch as a u32 BE at 0x54; BPM at 0x5a; beat-in-bar at 0x5c; next-beat/bar ms; effective BPM.
  - On-air: 0x2d and the six-channel 0x35 variant.
  - *Accept:* golden decode per capture; effective BPM is within 0.01 of what the deck displays (from the capture README).
- [x] **011-T1.4 (S)** proptest: `parse(any bytes, any port)` never panics.
  - *Accept:* 10k cases per parser in CI; regressions go to `proptest-regressions/`.
- [x] **011-T1.5 (M)** pcap replay harness: `(Instant, port, payload)` iterator from `pcap-file` + `etherparse`, with IP reassembly for fragmented UDP.
  - *Accept:* replays T1.0 files deterministically with original inter-packet timing.
- [x] **011-T1.6 (M)** `devices.rs` + `state.rs` (devices, beats).
  - Pure `DjLinkState::apply(Packet, Instant) -> Vec<DjEvent>`.
  - Expiry after 10 s, since CDJs send every 2.0026 s and mixers about every 1.5 s.
  - Name-based model detection.
  - *Accept:* the replay gives the expected `DeviceFound` / `Beat` / `DeviceLost` sequence; expiry is tested with synthetic time.
- [x] **011-T1.7 (M)** `net.rs` + threads.
  - socket2 bind on 50000/50001 with `SO_REUSEADDR` / `SO_REUSEPORT` and broadcast.
  - `libc::getifaddrs` IPv4 enumeration; **auto** interface pin (first interface a device is seen on, 169.254/16 preferred) with a pref override.
  - `Instant::now()` right after `recv_from`.
  - Threads `rmap-djl-50000` / `-50001`: 250 ms timeout, stop flag, `bounded(512)` `try_send` with a drop counter. `Drop` joins, but the drop happens on a helper thread.
  - Configurable `Ports` for tests.
  - *Accept:* a duplicate-interface warning is surfaced; no frame-thread join.
- [x] **011-T1.8 (S)** `DjLink::start` / `poll(now, beats_at)` / `snapshot` / `Drop`. `init_inputs` (`src/app.rs:2308-2372`) starts it when `djlink.enabled`; failure only warns.
  - *Accept:* the app runs identically with the feature off or the pref off.
- [x] **011-T1.9 (S)** Prefs (`djlink.enabled`, `djlink.interface`) and `UiAction::SetDjLinkEnabled` / `SetDjLinkInterface`, with exhaustive match arms in `src/app.rs`.
  - *Accept:* toggling at runtime starts/stops the threads without a frame hitch.
- [x] **011-T1.10 (S)** `ShowSection` Diagnostics rows (`src/ui/inspector/show.rs:497-578`): interface, devices (number, name, IP), beats/s, dropped packets.
  - *Accept:* the rows render with no devices, with devices, and after expiry.
- [x] **011-T1.11 (S)** Loopback wire test `tests/djlink_wire.rs`: replay T1.0 payloads to `127.0.0.1` ports and assert the snapshot. Pattern: `tests/rig_blackout.rs:195`.
  - *Accept:* green in CI, no LAN traffic.
- [ ] **011-T1.12 (S, hardware)** H1 passive: device list correct, beats seen, rmap sends nothing (verify with a capture).

## M2 — VirtualCdj + status + ClockLock (MVP complete) (spec §6.3–6.4, §8)

Order: T2.1 ∥ T2.2 → T2.3 → T2.4 → T2.5 → T2.6 → T2.7 ∥ T2.8 ∥ T2.9 → T2.10.

- [x] **011-T2.1 (M)** Builders: keep-alive, hello, claim stages 1–3, from DY/startup.adoc byte tables. CDJ-3000-compatible values: 0x35 = 0x64 and the claim byte 0x21. MAC via `getifaddrs` AF_LINK.
  - *Accept:* the bytes match beat-link's output **as a test oracle** (compare bytes; don't copy arrays), including 0x21 and 0x35.
- [x] **011-T2.2 (M)** `cdj_status.rs` + `mixer_status.rs`.
  - Size by datagram, not `lenr`. Handle XDJ-1000 at 0x11b and accept ≥0xcc.
  - Flags at 0x89; fall back to P1 (`isPlaying`) below 0xd4.
  - Track ref at 0x28–0x2f; types 1/2/5/6.
  - BPM at 0x92; pitch as a u32 at 0x8c; beat number at 0xa0; beat-in-bar at 0xa6.
  - Mixer: flags 0x27, BPM 0x2e, handoff 0x36.
  - *Accept:* golden per captured model; proptest arm added.
- [x] **011-T2.3 (L)** `vcdj.rs` claim state machine plus `rmap-djl-announce`.
  - **Auto (Q3a): claim 4 if free, else 7..15.** A fixed 1–15 via a pref.
  - Defend 7+ when a keep-alive or a stage-2/stage-3 claim uses our number.
  - **Holding 4 and a real player claims 4 → yield**: no defence packet; re-claim 7+ and surface it in Diagnostics.
  - Contested while claiming → next number. Contested while holding 7+ → stop and surface it.
  - Keep-alive every 1.5 s.
  - *Accept:* replayed collision scenarios, including the "real player boots as 4" yield; the Diagnostics row shows the claim state; no command packet types are ever built.
- [x] **011-T2.4 (S)** `rmap-djl-50002` receiver on the pinned interface.
  - *Accept:* the loopback test receives unicast status.
- [x] **011-T2.5 (M)** `DjLinkState` decks: master tracking and handoff observation (DY/sync.adoc), `MasterChanged` / `PlayState` / `OnAir` / `TrackLoaded` events.
  - *Accept:* the handoff replay gives exactly one `MasterChanged`.
- [x] **011-T2.6 (L)** `clock_lock.rs`.
  - Pure `ClockLock::update` → `SetBpm` / `Slew` / `Snap` / `Freewheel`, evaluated on `beats_at(rx)` **before** this frame's correction.
  - Wired into frame-order step 2, **only when `clock.source = DjLink`**.
  - Per-output offsets (Q9): `clock.offset_artnet_ms` → `tick_rig` samples `beats_at(now + a)`; `clock.offset_video_ms` → the pattern uniform and Look chain sample `beats_at(now + v)`. The quantise gate stays un-offset.
  - *Accept (synthetic):*
    - lock ≤2 beats;
    - ±3 ms jitter → ≤5 ms RMS / ≤15 ms max;
    - a ±8 % ramp has no bar jump;
    - dropout → freewheel at the last BPM, source stays selected, warning chip;
    - re-lock without going backwards;
    - the offsets shift rig and video independently.
- [x] **011-T2.7 (S)** Follow mode (Q6): follow the **tempo master**, switch on handoff, freewheel when the master stops. `djlink.follow = Master | Deck(n)`, default Master. The tap rule is already in T0.10.
  - *Accept:* the handoff replay moves the Clock with no bar jump; master stop → freewheel.
- [x] **011-T2.8 (S)** Add `ClockSource::DjLink` to the T0.10 picker. The label shows `DJ Link (CDJ n)` for the current master.
  - *Accept:* the picker switches Internal ↔ DJ Link ↔ MIDI clock live, with no phase jump on switching.
- [x] **011-T2.9 (M)** `DeckContext` in `EffectInput` (`deck: Option<&DeckContext>`): playing, on-air, beat-in-bar, `track_seq` wrapping counter.
  - *Accept:* `STILL` → `None`; `track_seq` bumps once per load.
- [ ] **011-T2.10 (M, hardware)** H1–H3, H7, H8 (spec §11), with phase error logged against rx stamps.
  - *Accept:* the spec §14 M2 criteria; existing demo shows follow with no project change.

## M3 — scene integration (rough)

- [x] **011-T3.1 (M)** `Modulator::DjLink{source: DeckValue, scale, offset}`, compiled unconditionally.
  - A provider behind a swappable cell in a `OnceLock`.
  - A picker entry and chips (`binding_picker.rs:14-41`, `primitives.rs:522,551,877`).
- [x] **011-T3.2 (M)** `Cue.djlink_trigger: Option<DjTrigger>` with `TrackChange`, `MasterChange` and `OnAir`.
  - `OnAir` is best-effort: it needs a DJM on the Link, and the usual Xone isn't (Q13). The UI says so.
  - Schema **v21**, stamp-only, including cue snapshots (`src/project/CLAUDE.md:64-69`).
  - `TrackMatch{title, artist, signature: Option<[u8;20]>}` (Q7): the signature is filled once M5 lands, and matching prefers it when present.
- [x] **011-T3.3 (S)** `TransportState::check_djlink_triggers`, next to the timecode triggers.
  - *Accept:* a trigger fires the cue in the same frame as the event.
- [x] **011-T3.4 (S)** Cue inspector UI for the trigger, and undo/redo via `Mutation`.

## M4 — Tier 2 dbserver (rough). The rekordbox-laptop path is deprioritised (Q14): kept, but not in HIL.

- [x] **011-T4.1 (M)** Field/message codec: the blob is omitted after a zero number argument; a segment can hold several messages.
- [x] **011-T4.2 (S)** Port discovery on 12523 → 1051: 4 tries with 1 s×n back-off, 10 s timeout.
- [x] **011-T4.3 (S)** Asking-number choice, all branches (spec §10).
- [x] **011-T4.4 (M)** `rmap-djl-meta` worker plus an LRU cache. Requests: metadata 0x2002 and cues 0x2b04 / 0x2104.
- [x] **011-T4.5 (S)** The `TrackMatch` trigger on title + artist (Q7).
- [x] **011-T4.6 (M)** `ui/browser/decks.rs` deck strip.
- [ ] **011-T4.7 (S, hardware)** H4 (4 players: clean "no asking number") and H5.

## M5 — Tier 3 NFS + analysis (rough). `rekordcrate` at a pinned, reviewed git rev (Q10).

- [x] **011-T5.1 (M)** XDR plus ONC-RPC over UDP: 250 ms retransmit, UTF-16LE opaque paths.
- [x] **011-T5.2 (M)** portmap GETPORT, MOUNT v1 `MNT`, NFSv2 `LOOKUP` per element, `READ` (2048 bytes; try 8192). Retry `.PIONEER` on HFS+.
- [x] **011-T5.3 (M)** A `rekordcrate` PDB library cache per (player, slot); `parse_anlz_tag` via `anlz::Section` for dbserver 0x2c04 blobs.
- [x] **011-T5.4 (M)** Beat grid (`PQTZ` / 0x2204) → `position.rs`, and `DeckValue::TrackPosition`.
- [x] **011-T5.5 (S)** `PSSI` → `DjEvent::Phrase` and a `DjTrigger::Phrase`.
- [x] **011-T5.6 (S)** Track signature (SHA-1, spec §3), checked against a beat-link reference value for 3 tracks. Backfill `TrackMatch.signature` and prefer it when matching (Q7).
- [ ] **011-T5.7 (S, hardware)** H4 via NFS, H6.

## M6 — HIL matrix + show-day docs

- [ ] **011-T6.1 (L, hardware)** H1–H10 on all four models, including the XDJ-700 (Q5), mixed setups and a DJM-900 session when available.
- [x] **011-T6.2 (S)** A DJ Link section in `docs/show-day-checklist.md`, covering the firewall prompt (R1), interface pinning, and output offset by ear.
- [ ] **011-T6.3 (S)** *(no key bindings were added, so `keyboard-accelerators.md` is unchanged; the `enabled` default waits for HIL)* Regenerate `specs/keyboard-accelerators.md` if bindings were added. Decide whether `djlink.enabled` should default to true after HIL.
