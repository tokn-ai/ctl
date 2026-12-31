# Proposal 0022: Terminal synchronization events

- Status: Implemented
- Created: 2026-12-31

## Summary

A viewer should converge on the same screen and requested history window
as a fresh attachment when output settles and communication succeeds.
Two operations change the live screen, **replace** and **advance**. Deliver verified
scrollback with **history_ready**. Only the first two can move the live
cursor through the PTY byte stream.

This extends [paged history](0013-terminal-history.md) and the
[desktop delivery design](0021-terminal-delivery.md). The client normalizes events at the
attachment boundary. Both local and SSH attachments already carry
the data we need. [On-demand scrollback](0023-on-demand-scrollback.md)
defines how much history each viewer requests.

## Motivation

A busy pane can advance while older rows are in flight. The previous
[Rust client](../../ctmux/client/src/history_sync.rs) emitted
`HistorySynced` once it had checked the rows. At that instant the
[renderer](../../apps/desktop/src/features/terminal/TerminalPresenter.ts)
could still need to reconstruct the scrollback and catch up to live output.
Restoring the event's checkpoint directly would rewind the screen.

The [desktop bridge](../../apps/desktop/src-tauri/src/state.rs) also sent
that checkpoint twice, once to show the screen and again with the rows.
The second event carried the full logical text as well as the styled
physical rows. The [WebView](../../apps/desktop/src/features/attachment/useAttachment.ts)
uses the physical rows for that reconstruction.

## Design

### One ordered attachment, three operations

Normalize the negotiated messages in
[`ctmux-client`](../../ctmux/client/src/lib.rs). The notation below
describes local operations. The existing binary frames stay compact.

| Operation | Wire source | Effect |
| --- | --- | --- |
| `replace(base, at, checkpoint, preview, manifest)` | Initial `attached` with checkpoint or a later `checkpoint` | Establish an authoritative screen at `at`. Invalidate earlier history work. Start the matching history transfer independently. |
| `advance(from, to, kind, data)` | `output` or `screen_delta` | Apply one contiguous range to the current screen. `kind` distinguishes raw PTY data from an atomic VT repaint. |
| `history_ready(base, rows)` | Verified pages, reconstructed history delta or exact cache hit | Supply the complete retained primary rows at the named base. Stage their installation off-screen. |

Keep one ordered stream per target and terminal. A new attachment retires
the previous one, including its outstanding callbacks. For paged history,
`base` is the attachment instance plus the checkpoint's `snapshot_id`.
Keep the checkpoint, sequence, history generation, truncation flag and
scrollback limit together under this identity. The byte offset alone
cannot identify a base. A resize can produce a new screen at the same
offset, and a cold restart can reuse a terminal ID.

The current attachment implies the scope of every frame. Keep the existing
event IDs for presentation acknowledgements. No new identifier or JSON
wrapper is needed on each output frame. Automation [subscriptions](../ctmux-protocol.md#event-subscriptions-in-1531),
shell metadata, input, leases and layout keep their own semantics.

### Applying a replacement

1. Validate the checkpoint and its paired history boundary. Retain one
   immutable checkpoint while the matching history is pending. Restore
   the screen, both buffers, cursor, modes, geometry and parser prefix.
   Show the preview immediately. A clear or generation change discards
   old saved rows, including any stale disk preview.
2. Acknowledge presentation after applying the screen. Accept subsequent
   output without waiting for older rows. If a reconnect resumes from a
   compatible applied cursor with no checkpoint, continue the existing
   screen directly. An incomplete or untrusted baseline needs replacement.
3. An advance must start at the expected raw offset. Raw output ends at
   `from + data.length`. A repaint covers its declared range even when
   its payload is much shorter. Apply it once, in full. Preserve the
   ordered VT writes needed to catch up a pending history installation.
4. On `history_ready`, check the base, reconstruct from its saved checkpoint
   and verified rows, then apply the intervening writes without repeating
   bells, terminal replies or other live effects. Recheck the base and
   applied offset at publication. If live output advanced, catch up before
   swapping. If the base changed, discard the stale result.
5. Release the saved checkpoint and replay buffer after successful
   installation or supersession. If bounded replay no longer covers the
   interval, keep the live screen and request a current checkpoint through
   the existing recovery path. Never splice rows by comparing text.

The renderer reports installation locally. `history_received` still means
the transfer was verified and can serve as a delta baseline.
`presentation_applied` still releases transmission credit. Neither proves
that scrollback is visible or committed to disk.

### Example

| Event | Live offset | What the viewer does |
| --- | ---: | --- |
| `replace(A, 100, …)` | 100 | Display the screen and start fetching A. |
| `advance(100, 140, raw, …)` | 140 | Apply 40 bytes to the screen. |
| `replace(B, 140, …)` | 140 | Adopt the resized grid. Cancel A. |
| `history_ready(A, …)` | 140 | Ignore the late completion from the old transfer. |
| `advance(140, 900, repaint, …)` | 900 | Apply the short paint and account for 760 raw bytes. |
| `history_ready(B, …)` | 900 | Build B off-screen, replay the paint once there and publish at 900. |

If a second resize creates C at 140 before the paint, even B's history
is stale. Matching its offset or history generation would be insufficient.
An older job may have passed validation in Rust before the renderer
started processing the new checkpoint. Check identity again when the
renderer publishes.

### Recovery and user experience

Use contiguous replay when a compatible renderer has the preceding state.
When replay is unavailable, resume from the replacement checkpoint and
apply its suffix. Only an authoritative replacement can bridge a missing
range. Keep foreground output lossless during ordinary delivery and
preserve the existing eligibility checks for coalesced background paints.

Track three independent facts in the client.

- **Live position** records what this renderer has applied. A compatible
  renderer can resume from it. Bytes received or cached alone cannot.
- **History installation** is pending, installed or incomplete for the
  current base. A late completion for an old base changes none of them.
- **Retention** records whether older rows fall outside the daemon's
  window. Installed history with `truncated=true` is a successful sync.

Keep the screen interactive while history is pending. Show a gap for
unresolved missing history and a retention notice for an installed,
bounded window. A skipped redraw alone leaves no permanent warning.

### Implementation

The desktop [presenter](../../apps/desktop/src/features/terminal/TerminalPresenter.ts)
retains a single decoded checkpoint while the history is pending. The
`history_ready` envelope contains `attachment_id`, `snapshot_id` and
`rows`. The TUI and desktop disk writer also keep the checkpoint from
`Replace` until use or supersession. The writer and native channel share
the same immutable array of decoded rows. The Rust client keeps the
verified bytes as a delta baseline. A renderer can publish a caught-up model
independently of the disk writer's commit.

In the [1,000-line workload](../rex-pty.md#2-how-bytes-become-snapshots-deltas-and-events),
977 unstyled 60-character rows at 80 columns produce the following sizes
using compact JSON and ASCII. This is a calculation for the two arrays
only, excluding the checkpoint, event fields and channel framing.

| Array | Previous | With `history_ready` |
| --- | ---: | ---: |
| Physical rows with padding and wrapping | 105,517 B | 105,517 B |
| Normalized logical lines | 61,552 B | 0 B |

Omitting the repeated lines saves 36.8% of these two arrays. This saving
applies to the desktop bridge. The [separate window change](0023-on-demand-scrollback.md)
reduces the amount of history transferred over SSH.

### Verification

We exercised the example through a temporary adapter using the existing
desktop presenter and headless xterm 6.0.0. The adapter retained the
checkpoint from `replace` and passed only the matching identity and rows
to its history completion handler.

- Early, late, concurrent, superseded, duplicate and same-offset replacement
  cases all matched a fresh presentation at 900. We compared both
  buffers, text, bold styling, wrap flags, cursor, dimensions and modes.
- A second case switched back from the alternate screen and checked the
  hidden primary rows. A subsequent clear rejected the old history.
- A checkpoint ending inside a UTF-8 character combined correctly with
  the next output range during live display and history reconstruction.

The [presenter tests](../../apps/desktop/src/features/terminal/TerminalPresenter.test.ts)
exercise ordered publication and invalid ranges. The [attachment tests](../../apps/desktop/src/features/attachment/useAttachment.test.tsx)
cover delayed history during live output, hidden acknowledgements and
catch-up. [Bridge tests](../../apps/desktop/src-tauri/src/dto.rs) check
the serialized fields.

We also reran the [live PTY comparison](../../ctmux/daemon/tests/traffic.rs)
with 120 progress updates interleaved with styled, scrolling lines. In
this Linux run, both delivery modes consumed 2,905 raw PTY bytes and
produced the same screen and history digest. Stream delivery used 121
frames and 4,478 bytes. State delivery used 17 frames and 1,233 bytes.
These counts cover live output and repaint frames only. Timing affects
batching. This checks that the rewrite preserves the existing
[delivery modes](0021-terminal-delivery.md).

## Invariants

- A new checkpoint supersedes older work even at the same raw offset.
  An earlier checkpoint on the same live stream cannot rewind it.
- A hole, overlap or invalid repaint never advances the applied cursor.
  A renderer cannot resume inside a repaint. A hidden renderer catching
  up to a native acknowledgement never returns daemon credit twice.
- History completion never advances the live cursor, replays input or
  resurrects rows discarded by a clear. Preserve the user's viewport
  where possible and leave a frozen TUI copy selection independent.
- The screen can continue while a history transfer or disk write is slow.
  Keep one pending base per consumer and retain existing replay bounds.

## Protocol impact

Protocol changes: none.

The event rewrite reuses `ctmux` 1.5.35 (build 35), including
the existing checkpoint, raw and repaint frames, page encodings and ACKs.
All earlier negotiated contracts keep their current behavior. Clients adapt
inline-only checkpoints locally and preserve legacy geometry handling.
The desktop bridge is private to the bundled application. No product
version or named wire contract changes are required for these events.
[Proposal 0023](0023-on-demand-scrollback.md) adds the budget in `ctmux` 1.5.36 (build 36).

## Out of scope

Retry exhaustion and backoff, point-in-time playback, archive durability,
retention limits, alternate-screen erase policy, automation event changes
and replacing the terminal emulator.

## Detailed specifications

- [Current checkpoint and replay rules](../ctmux-protocol.md#checkpoints)
- [Desktop renderer progress](../architecture.md#gui-render-progress-and-reconnect)
- [Observed replay and scrollback cutoffs](../rex-pty.md#4-when-to-replay-replace-or-show-a-gap)
