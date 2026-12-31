# Desktop scrollback performance

Refreshing 64 saved rows in a pane that already held 10,000 used to
take **1,197 ms**. The desktop spent 454 ms copying the other 9,936 rows
before it could acknowledge the screen. With a matching checkpoint the
desktop now verifies the 64 rows in place and finishes in **11 ms**.

The [on-demand protocol](proposals/0023-on-demand-scrollback.md) limits
what crosses the connection. These changes limit how much work xterm.js
does with that data. They use the existing `ctmux` 1.5.36 contract.

## What stays in memory

The daemon retains its usual history. Each desktop pane attached to a
peer supporting history windows keeps up to four screens or 256 saved
physical rows in xterm, whichever is larger. The daemon's limit and the
desktop ceiling of 10,000 rows still apply. At 30 rows high, a pane can
open with 64 rows and accumulate 256 without another request.

- Scrolling within a screen of the top asks for roughly four times the
  loaded depth. A pane remembers when its buffer filled even if the
  daemon reported no older rows when the shell first opened.
- Find requests all retained rows and can keep the older ones in Rust.
  Select All expands xterm. A frozen viewport, selection or active search
  can keep a larger buffer through new output. Once the user returns to
  the bottom and finishes reviewing, the next write releases the extra
  rows. Older peers keep full capacity.
- The [local preview](../ctmux/client/src/cache/preview.rs) returns up to
  64 logical lines within 16 KiB, including line separators. For large
  ordinary files Rust seeks to the last 64 KiB of committed data. A
  pending transfer can require verifying and joining two files first.
  Offline review loads the available local history on demand, including
  styles and wrap boundaries for synchronized physical rows. A stale read
  cannot replace a newer screen.

[Changing capacity](../apps/desktop/src/features/terminal/historyBuffer.ts)
through the xterm.js 6.0.0 option triggers a resize of both grids. The
adapter guards access to private buffer fields so it can restore scrolling
margins, tab stops and pending autowrap. If the expected fields are absent
it leaves capacity alone. Check these behaviors when upgrading xterm.js.

## What the renderer does on refresh

The [presenter](../apps/desktop/src/features/terminal/TerminalPresenter.ts)
anchors the last saved row with an xterm marker at a known sequence,
generation and grid size. When verified history arrives, it compares
text, padding, styles and wrap boundaries at that marker after outstanding
writes finish. The marker moves as older rows scroll out. A match keeps
the current parser, including bytes received after the checkpoint. The
synchronous comparison is limited to 65,536 cells.

On a mismatch the presenter can copy the surviving, disjoint prefix and
rebuild the window off screen. It inspects the primary grid without
opening a display, batches history into writes of at most 64 KiB and
opens the replacement display before finishing the grid. It replays new
output and publishes only after catching up with the live sequence.
A generation change discards the previous history and selection.

## Finding older output

[Proposal 0024](proposals/0024-bounded-history-review.md) splits the
search at a logical line boundary. On an 80 × 24 terminal with 10,000
saved rows, a jump to row 123 typically sends 256 recent rows and one
72-row page to JavaScript. Later searches reuse the verified window.
The user can keep reading the page after closing Find.

We measured four runs per configuration in fresh WebKitGTK processes,
alternating their order. After the initial 64-row preview we searched
for `build 00123`. The table gives medians through the visible highlight.

| First deep match | Merged renderer (`5666d423`) | Rust-backed Find |
| --- | ---: | ---: |
| Additional rows into JavaScript | 10,000 | 328 |
| JSON reply bytes | 1,952,275 | 66,289 |
| Elapsed | 1,115 ms | 193 ms |
| WebKit CPU | 760 ms | 295 ms |
| Peak WebKit RSS | 251 MiB | 217 MiB |

The fixture generated 10,024 green lines using `build `, a five-digit
row number and `crate compilation step completed` padded to 48 characters.
The final 24 lines formed the screen. We fed the fixture through AVT,
ran the desktop's Rust search and page methods and passed JSON replies
to the real renderer over a local test pipe. We sampled web process RSS
every 25 ms. The totals include local search, serialization, the test
bridge, parsing, xterm writes and rendering. They exclude the initial
preview, Tauri transport, daemon work, disk and SSH. WebKit memory
excludes Rust's shared decoded rows. Timings varied with system load.
In an earlier set of four runs during development the same search took
968 ms and 122 ms respectively. The row and byte counts were identical.

We also tried paging every screen in a separate renderer-only prototype.
With prepared replies, reading every screen of a 10,000-row log took
6.65 s with pages and 6.82 s with a single fill. Overlapping reads raised
WebKit CPU from 3.31 s to 4.57 s. Ordinary scrolling continues to expand
the live buffer. Only Find uses the read-only page.

The [native tests](../apps/desktop/src-tauri/src/state/history_find/tests.rs)
and [renderer tests](../apps/desktop/src/features/terminal/terminalFind.test.ts)
cover the split, replay, cancellation, selection and fallback behavior.

## Fill and refresh measurements

We compared `906998d816` with the updated desktop on 31 December 2026.
Each time below is the median of four runs. Elapsed time includes JSON
decoding, xterm write callbacks and installation. CPU time covers all
threads of the WebKit web process with 10 ms sampling granularity.

| Work per pane | Elapsed before | Elapsed after | CPU before | CPU after |
| --- | ---: | ---: | ---: | ---: |
| Install 64 styled rows | 62.5 ms | 50.5 ms | 50 ms | 40 ms |
| Install 1,024 styled rows | 154 ms | 74 ms | 105 ms | 60 ms |
| Install 4,096 styled rows | 438.5 ms | 140 ms | 250 ms | 100 ms |
| Install 10,000 styled rows | 976 ms | 268.5 ms | 480 ms | 220 ms |
| Install 10,000 rows with three styles each | 1,310 ms | 382 ms | 830 ms | 265 ms |
| Refresh 64 matching rows with 10,000 local | 1,196.5 ms | 11 ms | 1,100 ms | <10 ms |

The full 10,000-row fill delivered the same 1,410,142 bytes to xterm in
28 writes, down from 118. The matching refresh used one write of 3,089
bytes, down from 87 writes totaling 1,024,159 bytes. Its screen write
completed in 9 ms, down from 460.5 ms. These byte counts measure local
parser input. The network payload stayed the same.

For a local cache with 10,000 plain lines, the old renderer finished
installing all 10,000 in 590 ms. The new renderer finished its 64-line
preview in 9.5 ms and left the rest on disk. With a live 64-row checkpoint
arriving 40 ms after the preview screen, total time fell from 144 ms to
110.5 ms. These two preview paths intentionally do different amounts of work.

### Streaming into six panes

We measured one visible pane and five hidden panes in three fresh web
processes per configuration. Each pane started with 64 rows, then received
another 9,936. No pane requested older history during the stream.

| Configuration | Final rows per pane | Median change in resident memory | Median CPU for all six streams |
| --- | ---: | ---: | ---: |
| Before, windows available | 10,000 | +113.1 MiB | 1,660 ms |
| After, windows available | 256 | −7.9 MiB | 960 ms |
| Before, full capacity | 10,000 | +116.3 MiB | 1,200 ms |
| After, full capacity | 10,000 | +115.0 MiB | 1,200 ms |

Resident memory includes runtime caches and garbage awaiting collection.
Treat the small decrease as roughly flat. Memory growth with the smaller
buffer ranged from −10.6 to −5.9 MiB, compared with +110.7 to +114.1 MiB
before. Keeping full capacity showed no consistent streaming CPU benefit.

## Measurement recipe

1. Bundle the [desktop renderer](../apps/desktop/src/features/terminal/XtermRenderer.ts)
   with esbuild in production mode and use its pinned xterm.js 6.0.0.
   We used an offscreen GTK window, WebKitGTK 2.52.3 with software
   rendering, and an ephemeral Linux profile under WSL2.
2. Warm up with 256 rows. Use a 120 × 30 grid, a 10,000-row limit and
   numbered 80-character ASCII log lines padded to 120 columns. Color
   the first 80 characters indexed green. For dense rows use three
   disjoint spans with bold, italic and underlined text.
3. For fills, pass an empty preview, primary checkpoint and manifest to
   `restoreCheckpoint`. Parse the prepared row array and await
   `syncHistory`. Keep full capacity for the fill and refresh cases.
   For disk previews pass unpadded plain lines and await any
   `pendingHistory`.
4. For refresh, start at 64 rows with the cursor at the bottom. Write
   9,936 more lines with CRLF in chunks up to 64 KiB. At the applied
   byte offset replace the grid with the last 29 lines and a blank
   prompt row, then submit the 64 newest saved rows. In a separate check
   compare all 10,030 rows, cursor, viewport and selection before and
   after. Change text, color, wrapping and generation independently.
5. For six-pane runs sample process RSS 650 ms after initial installation
   and 1.5 s after streaming. Report the median of the paired differences.

These measurements exclude the next paint, Rust disk reads, Tauri IPC,
SSH and daemon work. Other platforms, fonts and workloads can differ.
