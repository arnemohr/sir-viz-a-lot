# 011 — Pro DJ Link: clean-room source log (T1.1)

Spec 011 §12 (Q2 = L1): `src/djlink/` is written from **protocol
documentation and captures**, never by translating beat-link. This log
records, per file, what each implementation was written from. beat-link was
consulted for *behaviour* only (timings, rules, which request to send) — as
the spec cites it — never read as code to port.

Snapshots used: dysentery @`f62a24b` (2026-08-02, EPL-1.0 docs),
crate-digger @`7c9d535` (2026-09-11; its `.ksy` / `.x` specs are offered
`EPL-2.0 OR MPL-2.0 OR LGPL-3.0-only`), RFC 1057 / RFC 1094 (public).

| File | Written from | Notes |
|---|---|---|
| `packet.rs` | dysentery `pages/startup.adoc` (keep-alive, hello, claim stages 1–3, CDJ-3000 templates, channel conflict, assignment finished), `beats.adoc` (beat packet), `vcdj.adoc` (CDJ / mixer status, flag bits, S~r~ / T~r~ / P~1~ tables), `mixer_integration.adoc` (on-air), `examples/{startup,status}_shared.edn` (header layouts) | Final-stage claim built at `26` bytes per the byte diagram (the prose says `2a`); size by datagram (XDJ-1000 `11b`). Six-channel on-air F~5~/F~6~ offsets `[unverified]`. |
| `state.rs` | `vcdj.adoc` (master flags / M~m~ / M~h~, beat number, beat-in-bar), `sync.adoc` (handoff), `startup.adoc` (2.0 s CDJ cadence → 10 s expiry), `beats.adoc` (mixer metronome not bar-aligned) | |
| `clock_lock.rs` | spec 011 §8 (own design) | No beat-link TimeFinder code or structure. |
| `vcdj.rs` | `startup.adoc` (claim series, 300 ms cadence, defence, assignment finished), `vcdj.adoc` §Creating a Virtual CDJ (keep-alives ~1.5 s) | Number rule is spec 011 Q3a (4 if free, yield to a real player, else 7..15). |
| `net.rs` | POSIX / macOS man pages (`setsockopt(2)` SO_REUSEPORT, `ip(4)` IP_BOUND_IF, `getifaddrs(3)`) | |
| `dbserver.rs` | `track_metadata.adoc` (port query, fields, message header, context setup, `2002` / `3000` render / `4101` items, `2204` beat grid, `2c04` analysis tags + reversed four-cc, teardown), `examples/dbserver_shared.edn` (DMST, header) | Asking-number rules: spec 011 §10 (behavioural, from the beat-link README / docs). Validated against the S05 capture. |
| `analysis.rs` | crate-digger `src/main/kaitai/rekordbox_anlz.ksy` (tagged sections, PQTZ, PSSI + mask, PWV5), `doc/.../anlz.adoc` | |
| `library.rs` | crate-digger `doc/.../exports.adoc` (file header, table pointers, page header, row index, album / artist / genre / key / track rows, DeviceSQL strings), `rekordbox_pdb.ksy` (track string offsets at `5e`) | Replaces `rekordcrate` (Q10 deviation): its row iterator can `expect`-panic and `release-show` aborts on panic. Validated on the S04 export.pdb. |
| `nfs.rs` | RFC 1057, RFC 1094, crate-digger `src/main/rpc/{mount,nfs}.x` (UTF-16LE opaque paths), crate-digger README (`/C/` USB, `/B/` SD, per-element LOOKUP, `.PIONEER`) | |
| `signature.rs` | FIPS 180-4 (SHA-1); composition per spec 011 §3 (behavioural) | |
| `pcap.rs` | libpcap / pcapng file-format specs, Apple PKTAP header (first two fields) | Test tooling. |
| `runtime.rs`, `metadata.rs`, `mod.rs` | spec 011 §6 / §8 (own design) | |

## Deviations from the spec, recorded while implementing

- **`libc` instead of `socket2`** (§7): `libc` was already in the lockfile and
  covers SO_REUSEPORT, IP_BOUND_IF and getifaddrs; no new crate.
- **Own PDB reader instead of `rekordcrate`** (Q10): see `library.rs` above.
- **Own SHA-1** instead of a crate (fixed test vectors; identity key only).
- **`Clock::align_beat_at` dropped**: `ClockLock` computes the lock-in
  correction itself (step forward, or a fast slew when slightly ahead) and
  applies it through `nudge_phase_rate`; the method had no caller.
- **`EffectInput.beats` NaN sentinel** instead of a debug-assert: stills and
  tests keep `..STILL` literals; production paths fill it, and
  `tests/phase_site_guard.rs` enforces that.
