# Proposal 0023: Load older scrollback on demand

- Status: Implemented
- Created: 2026-12-31

## Summary

Show the live screen immediately. Synchronize a small, verified window of
recent primary scrollback. Fetch older rows only when a viewer approaches
the top of its local history or explicitly asks for more. Each viewer
chooses its own depth. The daemon retains its normal history for everyone.

## Motivation

A full-window checkpoint can show up to 64 recent **logical lines** or 16 KiB
while the client fetches the entire styled window. Hiding that background
transfer from the user still costs bandwidth, decoding and disk writes.
The preview can omit styling and a wrapped line continuing on screen.

Simply stopping after the preview or the last byte page would leave an
unfinished transfer. The [current protocol](../ctmux-protocol.md#paged-history-projection-published-contract-1114)
verifies the whole manifest. Its pin expires after two idle minutes and
the [daemon](../../ctmux/daemon/src/server.rs) can delay session exit
while an incomplete transfer drains.

## Design

### At the live edge

Request the newest two screens of **physical rows**, with a
minimum of 64, independently of the visible grid. The daemon selects a
contiguous suffix of its transferable history before creating the manifest.
Keep styles, wrapping, the current row and byte limits, and the same
checkpoint boundary. Cap the uncompressed preview array at 1 KiB so the
checkpoint does not repeat most of a small window as JSON. Verify the
physical rows normally and acknowledge them with
`history_received`. Release staging resources after installation.

An idle viewer makes no request for the rest. Continue processing live
output as usual. The initial fetch size is independent of the local
scrollback budget. The [desktop](../xterm-scrollback.md) bounds its live
xterm buffer and remembers when older rows may have scrolled out, even
if the first manifest had no deferred rows. The raw CLI relies on its
host terminal for scrollback, so it requests one row.

### When a viewer scrolls up

1. Use rows already present. When the user scrolls within one viewport
   of the oldest loaded row and older rows are available, prefetch a
   larger window. Merely opening a tab or receiving output never triggers
   this growth. A wheel event handled by a full-screen program is input
   to that program.
2. Size the request from the current loaded depth and the desired reading
   position. For example, grow from 64 to 256, then 1,024 rows, capped at
   the transferable limit. Coalesce rapid scrolling into one outstanding
   request and remember the deepest pending demand. If live output has
   already filled the local window to the daemon's limit, stop requesting
   older rows.
3. Request a fresh checkpoint with the larger depth. Its new manifest can
   [reuse the verified rows](../ctmux-protocol.md#incremental-history-in-1426)
   on this transport. Reconstruct the complete requested window off-screen.
   This avoids keeping an old pin or an ever-growing replay buffer while
   waiting for the first scroll.
4. Keep the current reading position visible during the fetch. Account
   for newly scrolled rows from live output while tracking that position.
   Apply newer writes before publishing, following
   [Proposal 0022](0022-terminal-sync-events.md). Supersede stale work
   on resize, generation change or reconnect. If retention has passed
   the requested position, show the oldest available row and the limit.
   Never match lines by text.

On reconnect, carry the deepest outstanding request into the new
attachment. Omit the replay cursor until that request is satisfied. A
cursor-only resume can catch up live output without delivering any of
the missing older rows. Once the window is installed, the viewer can
resume from its applied cursor as usual.

Search across all retained history, select-all and explicit full-history
requests can go straight to full depth. Preserve a frozen TUI copy view.
An offline viewer can access only cached rows. A live daemon archive
continues to use the daemon's own store. Any local archive fallback must
indicate limited coverage when older rows were never fetched.

### Example

Suppose the daemon holds 10,000 numbered saved rows above a 24-row grid.
The numbers here identify test content only.

| User action | Window verified by this viewer | Rows newly needed from the daemon |
| --- | --- | ---: |
| Open pane | 9,937–10,000 | 64 |
| Stay at the prompt | Unchanged | 0 |
| Scroll up 10 rows | Unchanged | 0 |
| Approach the top | 9,745–10,000 | 192 with matching baseline |
| Keep scrolling | 8,977–10,000 | 768 with matching baseline |

If 20 more rows have scrolled off the grid before the first expansion,
the new 256-row window covers 9,765–10,020. The 64 verified original
rows still fit. A delta can supply 172 older and 20 newer rows. Live
output has already drawn those newer lines, so the client must install
the reconstructed window atomically without appending them again.

For the [80-column test input](../rex-pty.md#method-and-limits), each
unstyled physical row occupies 108 canonical JSONL bytes. The first 64
rows occupy 6,912 bytes instead of 1,080,000 for all 10,000. These are
decoded history sizes. Wire savings depend on compression, the preview,
the checkpoint and how often the user asks for larger windows.

### Measured response bytes

The [traffic test](../../ctmux/daemon/tests/traffic.rs) runs a shell on a
four-row PTY. It prints 1,800 numbered green lines and a completion marker.
The same checkpoint at the idle prompt contains 1,799 saved rows. These
Linux measurements include length prefixes and daemon responses. They
exclude client requests, acknowledgements and SSH transport framing.

| Transfer | Checkpoint | Compact pages | Zstd pages | Total local | Total with zstd |
| --- | ---: | ---: | ---: | ---: | ---: |
| Full reference | 5,376 | 252,328 | 4,130 | 257,704 | 9,506 |
| Initial 64 | 2,412 | 9,011 | 397 | 11,423 | 2,809 |
| Expand from 64 to 256 | 1,609 | 26,931 | 556 | 28,540 | 2,165 |

The expansion reuses all 64 verified rows. It sends 37,440 canonical
bytes of literals for 192 rows. Both page encodings reconstruct the same
digest as the corresponding suffix of the full window. The two requests
together cost 39,963 bytes locally or 4,974 with zstd. The extra round
trip matters on slow links. The savings depend on the workload.

To reproduce the comparison, run
`cargo test -p ctmuxd --test traffic bounded_transfers_reduce -- --nocapture`.

## Invariants

- The screen and the requested window converge independently. A verified
  small window is a successful sync. Deliberately deferred rows do not
  raise a gap warning or start a repair timer.
- Report deferred rows independently of source truncation. Both can be
  true. An explicit clear invalidates old rows, including disk previews.
- A depth request needs no input or resize lease. It cannot change another
  viewer's history, the shared grid, or PTY output sequence.
- Keep one bounded transfer per attachment. Fetching a larger window
  uses a new base, never an arbitrary offset into an expired snapshot.
- A small verified window must not overwrite a deeper valid cache as
  though the daemon had erased the older rows. Reuse older data only
  when its identity and continuity are verified.
- An already verified small window must allow normal session exit without
  waiting for unrequested rows.

## Protocol impact

`ctmux` advances from `1.5.35` (build 35) to `1.5.36` (build 36).
After negotiation, `attach_session`, `resume_attachment` and
`request_checkpoint` accept the optional `history_rows` budget. A depth
change requests a fresh paired checkpoint. The manifest reports how many
available rows precede this window in `deferred_rows`. Its counts, hash,
pages, delta and acknowledgement cover exactly the selected suffix.
`scrollback_limit` preserves the actual emulator capacity.

Earlier contracts and open requests omitting the budget keep full-window
transfers. An ordinary `request_checkpoint` without a new budget keeps
the current attachment depth. No product release or other contract changes.

## Verification

The [daemon tests](../../ctmux/daemon/tests/reconnect/history_window.rs)
compare simultaneous viewers on one PTY, then expand, recover and resume a
bounded view without changing the other. The [desktop tests](../../apps/desktop/src/features/attachment/useAttachment.test.tsx)
check the visible row after intervening output. The [TUI process tests](../../apps/tui/tests/cases/workflows.rs)
exercise a reopened pane while the original terminal keeps writing.

## Out of scope

Arbitrary historical playback, deeper server retention, archive format
changes, recovery after retry exhaustion and replacing the live renderer.

## Unresolved questions

- Does repeated checkpoint restoration cause visible movement or excessive
  work during fast scrolling over SSH? Compare progressive growth with a
  single full expansion on first demand.
- What minimum initial depth and prefetch distance hide remote latency
  without overfetching for inactive panes?

## Detailed specifications

See [per-attachment row budgets](../ctmux-protocol.md#on-demand-scrollback-in-1536)
and [client persistence](../ctmux-workspace.md#local-terminal-persistence).
