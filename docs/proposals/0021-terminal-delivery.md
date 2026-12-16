# Proposal 0021: Terminal delivery and desktop state

- Status: Proposed
- Created: 2026-12-16

## Summary

Keep one authoritative PTY journal on the daemon and move the desktop
toward one Rust terminal model per attached pane. Lower the cost of hidden
tabs first. Keep xterm for interactive rendering and safe resume during migration.

## Motivation

A redraw can trigger work in the daemon, transport, native cache and WebView
even when the user cannot see that pane. A terminal running a build can also
append scrollback between redraws. Skipping arbitrary output risks losing
that history, shell state, a bell or a request for input.

## Design

### Daemon delivery

The daemon keeps parsing all PTY bytes. Each viewer selects how it wants
live output delivered. The default stream preserves all bytes. Hidden desktop
panes may receive changed runs of styled cells from AVT. Each opted-in
viewer retains up to 65,536 visible cells. The daemon takes the next sample
at the send deadline, without replaying the journal into a second emulator.
It uses raw bytes for uncertain updates and changes to scrollback.
Existing checkpoint recovery, paged history, history
hashes and incremental transfers remain independent of that choice.

The Rust client validates each range as an atomic write. A background
history transfer can replay the same write against its checkpoint. Statistics
count the actual bytes on the wire. The daemon reuses a scrollback size sample
across proven overwrites and the desktop samples local history on demand.

### Desktop presentation

The desktop tracks a bounded AVT grid alongside xterm. Rust acknowledges
eligible hidden writes after applying them, samples activity rows for the
extension workers and retains the delivered bytes for xterm. On reveal or
at a replay boundary, xterm catches up in order. Its local acknowledgement
does not repeat the daemon acknowledgement. Unsupported writes still use
the live renderer. See [render progress and reconnect](../architecture.md#gui-render-progress-and-reconnect)
for the separate delivery and resume positions.

### Subsequent stages

1. Maintain one native model per pane. Feed it validated changes in sequence
   order. Compare its cursor, grid, styles, modes and scrollback against xterm
   on recorded test workloads before making it responsible for resume.
2. Derive row updates, history mutations and statistics from that model.
   Batch disk writes separately from input and rendering. A durable cache
   position must describe a complete recoverable state. Recover from a
   checkpoint if local replay cannot bridge a gap.
3. Send the WebView only the visible rows that changed, cursor changes and
   metadata. On tab selection or scrolling, supply a coherent viewport at a
   known revision. Keep activity detection and terminal replies running for
   hidden panes. Retain xterm until these behaviors match.

## Invariants

- The daemon can serve a raw viewer, a state viewer and a reconnecting
  viewer simultaneously. An attachment preference grants no ownership.
- Original byte positions govern flow control and resume. Renderer progress,
  native model progress and durable cache progress can differ.
- A compact paint has one start and one end. Neither replay nor recovery
  may split it. A checkpoint can replace an incompatible baseline.
- User input, leases, liveness and terminal replies must keep moving while
  a history transfer, repaint or disk commit is pending.

## Protocol impact

`ctmux` 1.4.26 (build 26) advances to 1.4.27 (build 27) with the optional
`set_delivery_mode` request and binary `screen_delta` frame. 1.4.28 (build 28)
adds the [styled form](../ctmux-protocol.md#styled-screen-updates-in-1428).
Earlier clients keep streaming with this daemon. New clients still read
1.4.27 ASCII updates. `ctmux_control` remains 1.1.4 (build 4).

## Out of scope

The first stage leaves the archive format, remote storage, shell and TUI
delivery defaults, and the renderer implementation in place.

## Unresolved questions

Which compatibility checks would let the native model own resume without
retaining xterm replay bytes? How should viewport
revisions survive reflow and a simultaneous scrollback fetch?

## Detailed specifications

See [wire format](../ctmux-protocol.md#background-screen-updates-in-1427),
[renderer progress](../architecture.md#gui-render-progress-and-reconnect)
and [traffic counters](../ctmux-local-control.md#data-frame-statistics-114).

Run the daemon comparisons and desktop regression tests from the repository
root on a Unix host.

```sh
cargo test -p ctmuxd --lib repeated_paint_wire_cost -- --nocapture
cargo test -p ctmuxd --test traffic measure_background_delivery -- --ignored --nocapture
cargo test -p ctmux-app --lib state::hidden_tests
cargo test -p ctmux-app --lib state::projection
```

The first fixes frame boundaries for 120 two-row redraws. The second
runs a disposable PTY for each mode, interleaving numeric progress with
styled, scrolling lines. It checks the raw offset, final screen and history
hash, and compares the counted delta frames against daemon statistics.
It reports only live output and delta frames, including their headers.
Timing and frame counts depend on the host. The desktop tests cover replay,
detach, disconnect, terminal controls, sampling and invalid baselines.
Measure CPU and input latency separately before moving resume to Rust.
