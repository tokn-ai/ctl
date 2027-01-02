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

## Continuous scrolling

**Draw only the visible saved rows.** This gave us the shortest wait
after Find and the lowest CPU cost for reading the entire log.
[Proposal 0025](proposals/0025-virtual-history-viewport.md) describes how
to keep verified rows available while a person reads. Both experimental
readers live under
[`scripts/scrollback`](../apps/desktop/scripts/scrollback/). The shipping
desktop still uses the full-window handoff.

We compared three readers on 1 January 2027 using the desktop at
`63c9d107` and xterm.js 6.0.0. Each started with 256 recent rows and
the same 80 × 24 screen.

- **Full** installs all 10,000 saved rows through the desktop presenter,
  then scrolls the live xterm. This gives a single-fill baseline for
  long reads. Ordinary upward scrolling in the app can require several
  progressively larger checkpoints.
- **Pages** keeps two input-disabled xterms. It writes styled rows to
  the spare terminal and swaps them as the viewport moves.
- **Direct** keeps the same two pages of data, draws typed style runs
  as text spans and moves the existing DOM rows when the view shifts
  by less than a screen. Only the live xterm receives terminal output.

### Results

| Measurement | Full | Pages | Direct |
| --- | ---: | ---: | ---: |
| Find handoff, first view | 235 ms | 43 ms | 15 ms |
| Find handoff and nearby reading, CPU | 470 ms | 190 ms | 80 ms |
| Find handoff and nearby reading, peak RSS | 254 MiB | 228.8 MiB | 222.9 MiB |
| Full pass, first view | 222 ms | 41 ms | 12 ms |
| Full pass, elapsed | 6,771 ms | 6,593 ms | 6,543 ms |
| Full pass, CPU | 3,630 ms | 4,340 ms | 2,170 ms |
| Full pass, peak RSS | 266.3 MiB | 243.1 MiB | 210.8 MiB |
| Full pass, p95 per move | 17 ms | 18 ms | 17 ms |
| Dense pass, elapsed | 10,202 ms | 13,010 ms | 7,376 ms |
| Dense pass, CPU | 10,580 ms | 14,460 ms | 7,400 ms |
| Dense pass, peak RSS | 495.6 MiB | 288 MiB | 244.5 MiB |
| Dense pass, p95 per move | 29 ms | 53 ms | 25 ms |
| 480 one-line positions, CPU | 3,410 ms | 3,180 ms | 1,500 ms |
| 12 distant jumps, CPU | 400 ms | 500 ms | 60 ms |
| 160 moves with live output, CPU | 1,880 ms | 2,410 ms | 1,640 ms |
| 1,218-row selection, copy time | 4 ms | 12 ms | 9 ms |

CPU and RSS refer to the WebKit web process. The ordinary pass moves
up 24 rows at a time from row 9,743 through row zero, checking 407
positions. The dense pass uses the same text with 15 style runs per row.

For the Find case, the desktop revealed `build 01266` in a 72-row
result page. We closed Find, pressed Page Up and started the timer one
line from its upper edge. The full reader continued through the app's
Arrow Up handler and replacement checkpoint. The other readers took
over at the same row using the fixture's retained snapshot. Both sent
840 rows in two reads (163,802 bytes) over 13 positions. The full reader
sent 10,000 rows (1,950,001 bytes). These are local JSON row arrays.
The real desktop currently releases its native window when Find closes.

On a full pass the two bounded readers both fetched 9,792 rows in 26
reads. Each new page reused its intersection with the previous one.
The two read-only xterms still parsed **11,592** rows in total.
Direct rendering avoided that work. On the ordinary log, frame pacing
kept overall elapsed time similar despite the lower CPU cost. On dense
output, drawing only visible rows also shortened the total pass.
It still took 25 ms at p95, above a 60 Hz frame budget.

System load affected the timings. Across the three ordinary passes,
WebKit CPU ranged from 2.88 to 5.29 s for Full and 1.79 to 3.20 s for
Direct. Direct used less CPU in each paired run. Long copies were slower
with paging because missing rows had to be retrieved.

### When prefetch helps

For moves of at most one screen, both prototypes start a neighboring
read within three screens of an edge. Large jumps skip prefetch. With
immediate local replies, Direct's p95 across all moves was 17 ms with
or without prefetch.

We repeated the full pass with a fixed **30 ms delay per reply**.
This stress test simulates a busy local source. It does not measure
network latency. For each trial we took the p95 of the 25 moves that
crossed a page boundary.

| Boundary p95 with injected delay | Prefetch off | Prefetch on |
| --- | ---: | ---: |
| Pages | 66 ms | 22 ms |
| Direct | 38 ms | 17 ms |

The number of reads stayed at 26 for each pass. Changes of direction
can waste a speculative read. Keep just one in flight.

### Fidelity and limitations

The verification case compares the entire grid before selection, with
selected CJK text and after 40 new lines arrive with `bridge` selected
across a soft wrap. It also checks combining marks, non-BMP text,
duplicate prompts, literal markup, colors and text attributes.
A simulated selection from row 383 to row 1,600 copies the same 98,545
UTF-8 bytes, including hard newlines and printed spaces. The bounded
readers keep endpoints in snapshot coordinates and page in missing
rows when copying. For each font size tested (8, 9, 13, 16, 19 and
20 px), all three readers produced identical grid and copy digests.
The stream case writes one new line per move and checks that the
live terminal alone answers the cursor-position query.

The experiment uses xterm's private Unicode service and generated CSS.
It uses synthetic mouse events for the wrapped word and cell coordinates
for the long selection. System clipboard access, native drag autoscroll,
link gestures and accessibility still need testing in the application.
The runner moves one step at a time against an immutable snapshot.
Superseded reads, resizing, retention expiry and the return to live
output still need integration tests.

### Reproduce the comparison

The [runner](../apps/desktop/scripts/benchmark-scrollback.mts) needs the
desktop's installed pnpm dependencies, Node 24, Linux with an X11 display,
`dbus-run-session` and Python 3 with PyGObject, GTK 3 and WebKit2 4.1
introspection bindings. We used software rendering in WebKitGTK 2.52.3
under WSL2. Run from the repository root.

```sh
REPEATS=3 pnpm --filter ctmux-app exec node scripts/benchmark-scrollback.mts
PREFETCH=0 REPEATS=3 pnpm --filter ctmux-app exec node scripts/benchmark-scrollback.mts walk
READ_DELAY_MS=30 REPEATS=3 pnpm --filter ctmux-app exec node scripts/benchmark-scrollback.mts walk
PREFETCH=0 READ_DELAY_MS=30 REPEATS=3 pnpm --filter ctmux-app exec node scripts/benchmark-scrollback.mts walk
TEXT_SIZE=16 pnpm --filter ctmux-app exec node scripts/benchmark-scrollback.mts verify
```

Each JSON line represents a fresh offscreen web process. The runner
rotates reader order across repetitions. The tables use the median of
three trials. First view includes the read, JSON decoding, installation
and the animation frame with the requested first and last rows in the
DOM. This measures readiness for paint. The p95 for subsequent moves
excludes the first view. The CPU counter advances in 10 ms increments.
We sampled resident memory every 25 ms, including runtime caches and
memory awaiting collection. `growth_mib` is the peak above the warm
baseline.

The local [fixture](../apps/desktop/scripts/scrollback/webkit.py) prepares
JSON rows outside WebKit. Timings include the test bridge. They exclude
Tauri, the daemon, SSH and cache I/O. WebKit RSS excludes the Rust window.
On this 64-bit Linux build, decoding the two 10,000-row arrays through
`serde_json` and measuring them with [`decoded_rows_bytes`](../ctmux/client/src/history.rs)
gave 2,320,000 bytes for the ordinary log and 5,200,000 for the dense
one. Each row used 56 bytes plus 80 bytes of text. The decoder reserved
four 24-byte style slots for one run and 16 slots for 15 runs. Both
fixtures fit the 8 MiB native budget per window. The cache writer can
share this allocation.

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
