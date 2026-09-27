# src/djlink — Pro DJ Link input (spec 011)

Read `specs/011-pro-dj-link.md` (§6, §8, §10) and the clean-room log
`specs/011-pro-dj-link-sources.md` before editing.

## Load-bearing rules

- **Clean-room (Q2 = L1).** Write from the dysentery / crate-digger docs,
  RFCs and captures. Never translate beat-link code; log new sources in the
  sources file.
- **Every parser is total.** Network bytes, dbserver replies, `export.pdb`,
  ANLZ files and pcaps are untrusted, and `release-show` aborts on panic —
  no unchecked indexing, no `unwrap` / `expect` on data, bounded loops.
  Each parser has a proptest "never panics" case; add one for new parsers.
- **Never send commands.** rmap is a virtual player: hello, claim,
  keep-alive and number-in-use defence are the only packets it builds
  (`packet.rs` builders). No status, beats, sync, fader-start or load.
- **State lives on the frame thread.** Receive threads only parse, stamp
  `Instant::now()` right after `recv_from` and `try_send`; `DjLinkState` is
  pure and driven by `DjLink::poll`. Blocking I/O (dbserver, NFS) runs only
  on `rmap-djl-meta`.
- **Clock lock order.** `DjLink::lock_update` must see the clock *before*
  this frame's corrections (`beats_at(rx)`), and the app applies them in
  step 2 of the frame order (`app.rs` `drain_external_clock`) — only when
  `ClockSource::DjLink` is selected. Corrections never move the beat count
  backwards.
- **Dropping `DjLink` joins threads** (~250 ms each): the app drops it on a
  helper thread (`stop_djlink`), never on the frame thread.
- **Packets are sized by the datagram**, not by their length field (the
  XDJ-1000 writes that field wrong), and status length does not tell the
  model generation apart (a CDJ-2000NXS on fw 1.44 sends `0x11c`).

## Tests

- Unit tests + proptests live in each file; `packet::testdata` builds
  synthetic datagrams from the documented tables.
- `tests/djlink_replay.rs` replays the vendored dysentery captures
  (`tests/fixtures/djlink/`, EPL-1.0 test data): claim sequence, Link
  load/play, real-timing clock lock, dbserver codec on S05, `export.pdb`
  rebuilt from the S04 NFS pull.
- `tests/djlink_wire.rs` runs a real `DjLink` on loopback (announce off —
  the virtual player would broadcast on the real network).
- Hardware checks (H1–H10) are in spec 011 §11 and
  `docs/show-day-checklist.md` § Pioneer DJ Link.
