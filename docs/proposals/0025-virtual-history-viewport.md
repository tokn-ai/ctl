# Proposal 0025: Read saved terminal rows in a virtual viewport

- Status: Proposed
- Created: 2027-01-01

## Summary

Keep xterm.js in charge of the running terminal. When a user scrolls
beyond a Find result, render the visible saved rows directly from the
verified desktop history window. Keep at most two small pages of rows in
JavaScript. Return to xterm when the user reaches its recent history.

The [benchmark](../xterm-scrollback.md#continuous-scrolling) implements
both candidate readers outside the app. The desktop still expands
ordinary scrollback at the edge of a result page.

## Motivation

[Proposal 0024](0024-bounded-history-review.md) made a single jump
inexpensive. A user can find an error, close the search bar and read
the preceding lines. Going just one line beyond the result page can
still cause a second checkpoint and a 10,000-row replay.

Reading every screen is a different workload. Two reusable xterm pages
can hide much of the next page's loading time. They still parse style
escapes and build terminal cells for every row, including rows common
to both pages. Drawing the visible rows directly reduces that CPU cost
and keeps less resident memory in the WebView.

## Design

### Keep one verified source while reading

Today the desktop releases the native Find window when Find closes.
If the user is looking at an older result, let the reader keep that
window until the user leaves the saved history. Closing the bar clears
search results and search highlighting. A manual selection survives.
End, typing or a return to live output releases the reader's reference.
A search that remains open can still need its own reference to the same
allocation.

Keep the existing [native budget](../../apps/desktop/src-tauri/src/state/history_find.rs).
Charge the full shared allocation once, including during a pending copy.
If the window is unavailable, continue through the current full-window
path. Do not open a second copy of the history to service a page turn.

### Move the viewport

Index physical rows relative to the first verified live row, as Find
does. Bind every read to the attachment and snapshot. A request for a
new position supersedes earlier moves. Keep the previous frame until a
complete, current viewport is ready. Use the same row coordinates for
the scrollbar, wheel, keyboard, selection and Find highlights.

For an 80 × 24 pane with 10,000 saved rows and no wrap at the split,
xterm starts at saved row 9,744. The experiment moves by 384 rows per
page, with room for the viewport and one screen on each side. For
example, with row 1,234 at the top, the page covers rows 1,128 through
1,583. Moving up to the preceding page needs just rows 744 through
1,127. The two pages share 72 rows. The reader draws only 24.

Adapt the stride to the grid so a read fits 512 rows and 65,536 cells.
Use one spare page for a recent reverse move or the next read in the
current direction. A large jump should request the destination directly.
Discard obsolete replies without moving the viewport. At the join, paint
the overlapping rows from the same verified window and switch to the
live buffer at the corresponding position without repeating a line.

### Select across boundaries

Keep the anchor and focus as cell coordinates in the same snapshot.
Only highlight the visible portion. At copy time, read any missing
ranges in bounded chunks. Convert columns to text using the same wide
and combined cells as the terminal. Preserve printed spaces, join soft
wraps, and insert a newline at hard breaks. If the snapshot or either
endpoint expires before the last chunk arrives, cancel the copy and
leave the clipboard untouched.

## Invariants

- Only the live parser consumes PTY output, sends replies and advances
  the resume cursor. The alternate screen stays in xterm.
- Saved text enters the DOM as text. Styles come from typed attributes.
  A row's style offsets count Unicode scalars. Selection uses grid cells.
- New output can advance the live tail while a surviving row stays in
  place. Enforce retention as it advances. Invalidate on a lost marker,
  generation change, resize, detach or replacement. Never identify a
  position by searching for identical text.
- Keep ordinary scrollback as the fallback on an unverified join, an
  unsupported grid, a failed page read or an unsupported renderer.

## Protocol impact

Protocol changes: none.

The proposed reader uses the desktop's existing local page operation.
The daemon's `ctmux` 1.5.36 contract, history depth requests, cache format
and retention policy stay unchanged.

## Out of scope

Changing network history depth, searching on a remote daemon, replacing
the live parser, navigating between prompts and replaying arbitrary
points in time are separate work.

## Unresolved questions

- Can the desktop share metrics, the color palette and Unicode widths
  with xterm through a supported interface? The prototype uses private
  xterm 6 details. Test fallback fonts, fractional scaling and platform
  differences before enabling it.
- How should a copy that still needs rows integrate with synchronous
  browser copy events? Exercise real drag autoscroll, modifier gestures,
  file and web links, clipboard actions and accessibility in the app.
- Should an inactive pane keep a visible page but give up its native
  allocation under memory pressure? The experiment measures one pane.
- After the Find handoff works, can ordinary scrolling use the same
  reader on partially fetched windows? Preserve the depth progression
  in [Proposal 0023](0023-on-demand-scrollback.md).

## Detailed specifications

See the [measurements and reproduction steps](../xterm-scrollback.md#continuous-scrolling)
and the [experimental page cache](../../apps/desktop/scripts/scrollback/pages.ts).
