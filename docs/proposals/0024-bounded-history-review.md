# Proposal 0024: Find saved output outside the live terminal

- Status: Implemented
- Created: 2026-12-31

## Summary

Find searches the whole retained window. Rust searches older saved rows
and xterm.js searches the recent history and screen. A jump to an older hit
opens a small read-only xterm over the running terminal.

## Motivation

[On-demand scrollback](0023-on-demand-scrollback.md) lets a viewer start
with 64 physical rows. A search for one older match used to copy all
10,000 saved rows into JavaScript, render them in xterm and search the
expanded buffer on each edit. The desktop already has the verified rows
in Rust before that copy.

## Design

### Share a verified window

When a search starts in a short primary buffer, the desktop asks for the
full retained depth as usual. It tags the request with a local Find ID.
A preceding automatic checkpoint can still arrive. Only a complete
matching window with no deferred rows can supply older matches.

The [attachment actor](../../apps/desktop/src-tauri/src/state.rs) gives
the ordinary cache writer the whole window. For Find it shares that same
row allocation and sends xterm a suffix of at least four screens or 256
rows, whichever is larger. A soft wrap at the split moves the entire
logical line into xterm. For example, if `br` ends row 9,743 and `idge`
starts row 9,744 of 10,000, xterm receives 257 saved rows at 80 × 24.
Only xterm searches this occurrence of `bridge`.

The [presenter](../../apps/desktop/src/features/terminal/TerminalPresenter.ts)
marks the join before replaying newer output. It checks the text, styles
and wrap flags of the suffix at the live write barrier. The first row
then stays anchored while new output can append up to 256 more rows
within the pane's limit. Each row that falls outside retention removes
the corresponding matches.

### Search and display

The [Rust scanner](../../apps/desktop/src-tauri/src/state/history_find/search.rs)
runs on a blocking worker. The [desktop index](../../apps/desktop/src/features/terminal/terminalFind.ts)
combines its immutable matches with the mutable tail. Row zero is the
first xterm row. Each saved endpoint uses a negative row multiplied by
the column count plus a Unicode scalar offset. Ranges are half open.
For example, on an 80-column grid, `[-80, -74)` selects the first six
scalars on the last saved row before xterm. The reader maps those offsets
to actual xterm cells for wide and combined characters.

A jump usually reads three screens. The [reader](../../apps/desktop/src/features/terminal/historyFind.ts)
renders literal rows and typed styles in an input-disabled xterm. It
opens the display before writing and waits for the target viewport to
paint. The pane holds at most one visible page and one incoming page.
Later navigation supersedes earlier replies.

Closing Find releases the native window. A visible page stays readable
until the viewer leaves it. Reaching the edge requests ordinary
scrollback and carries over the review distance if the history is still
aligned. End or typing returns to the live terminal. Select All uses the
ordinary full window.

## Invariants

- Only the live terminal parses PTY output, sends replies and advances
  the resume cursor. The alternate screen searches its own grid.
- Check the caller's window, attachment, Find ID and snapshot ID. Retire
  saved results on replacement, resize, detachment or loss of the anchor.
- Charge the entire [decoded row allocation](../../ctmux/client/src/history.rs)
  while it is referenced by Find. Limit it to 8 MiB per window and
  16 MiB across the process. A page or suffix may contain at most 512
  rows and 65,536 cells.
- Prefer the ordinary full-window search when the join cannot be proven,
  a native read fails, Unicode offsets are ambiguous or a search exceeds
  its limits. The native limits are 32,768 matches, 4,096 bytes per query
  and 256 KiB per logical line. A fallback can require another checkpoint.

## Protocol impact

Protocol changes: none.

The desktop adds optional `find_id` and `find_prefix` to its internal
Tauri messages and a local `attachment_history_find` command for search,
page reads and release. The `ctmux` 1.5.36 contract, cache format and daemon
retention policy are unchanged. The existing checkpoint request still
sets the attachment's depth. Older peers and offline previews use the
existing renderer.

## Out of scope

Continuous paging, cross-page drag selection, indexing offline caches and
reducing the cold history transfer from the daemon remain separate work.

## Unresolved questions

None.

## Detailed specifications

See [desktop scrollback performance](../xterm-scrollback.md#finding-older-output)
for measurements and the comparison with continuous paging.
