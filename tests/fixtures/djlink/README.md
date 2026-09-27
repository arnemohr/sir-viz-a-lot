# DJ Link test fixtures (spec 011, T1.0)

Packet captures replayed by `tests/djlink_replay.rs` through rmap's own
pcap reader (`src/djlink/pcap.rs`), parsers and state machine.

## `dysentery/` — vendored, EPL-1.0

Real captures from two **CDJ-2000nexus players on firmware 1.44**, taken
2026-07-29 for the [dysentery](https://github.com/Deep-Symmetry/dysentery)
protocol analysis (`doc/assets/captures/`). They are **test data only** —
no shipped code reads them — and are covered by dysentery's licence, the
Eclipse Public License 1.0, copied here as `dysentery/LICENSE`
(spec 011 §13 Q11). Each directory keeps the original `NOTES.md` (the lab
record) and `cmd.txt` (the `tcpdump` invocation).

| Session | Tap | Used for |
|---|---|---|
| `S01-cold-boot-a` | bridge1 | the 3 × hello / 3 × 3 claim sequence |
| `S02-deck-b-joins` | bridge1 | a joining deck, single final-stage claim |
| `S04-media-insert` | bridge1 | NFS pull of `export.pdb` (rebuilt byte-exact, 692 tracks / 329 artists) |
| `S05-link-browse` | pktap | dbserver over TCP 1051, both directions |
| `S06-load-and-play` | pktap | status (0x11c bytes), beats, master, Link load; the real-timing clock-lock test |

`pktap` captures record broadcast frames twice (both member interfaces);
the tests tolerate the duplicates exactly as the live path must.

## Own captures (to add — Arne, T1.0b)

Per model (XDJ-700, XDJ-1000, CDJ-2000NXS, CDJ-2000NXS2), as
`<model>/<scenario>.pcap`, with a README listing model, firmware and
scenario: boot, idle, play / pause, pitch sweep, master handoff, track
load (USB and SD), on-air with a DJM-900 when available. Capture on a tap
that sees unicast (a mirror port, or `tcpdump -i pktap,<if>…`), or status
packets will be missing — see dysentery's captures README.
