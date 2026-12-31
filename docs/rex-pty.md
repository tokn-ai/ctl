# Rex and ctmux from the PTY to scrollback

**A missed replay and missing lines are independent.** Redrawing the same
line filled both servers' replay buffers while every numbered line survived.
Scrolling just 744,000 bytes through ctmux evicted lines while every byte
was still replayable. A third failure can happen later when a viewer cannot
install a complete history window.

We compared [Rex Server 1.0.1](https://blob.superlogical.com/api/releases/rex/stable)
(`fd6318a2`, API revision 31) with ctl `0.2.0` at `32a859f2`
([ctmux 1.5.35, build 35](ctmux-protocol.md)). Measurements used isolated
Linux servers, local Unix sockets and identical synthetic PTY output. We
checked the Rex build's `GET /llms.txt` and its observable behavior. Rex's
private implementation and native client storage remain unverified.
[Method and limits](#method-and-limits) describes how to repeat the tests.

## 1. How programs talk to the PTY

Both children ran in the foreground with file descriptors 0, 1 and 2 on
the same slave PTY. Three writes to stdout, stderr and stdout produced
`OUT-AERR-B-END` on both viewers. Once those writes reach the master, there
is one ordered output stream. A read can contain several writes or part of
a character or escape sequence. The PTY line discipline can transform
bytes or echo input. The test child used raw mode to make comparisons exact.

| Path | Rex | ctmux |
| --- | --- | --- |
| Program | The server owns a terminal block. A new viewer reads its current state while the program continues. | The daemon owns a PTY and emulator per terminal. [Unix workers](../ctmux/daemon/src/session/unix_workers.rs) poll a [nonblocking master](../ctmux/daemon/src/session/unix_pty.rs), read up to 16 KiB at a time and wait for child exit separately. |
| Typing | `client.key` or `com.superlogical.terminal.write` on the JSON control connection. Terminal data flows downstream. | An attached input owner sends `input` bytes. [One-shot pane input](rex-wire.md#pane-input-in-ctmux-1534) has separate admission rules. |
| Resize | The block owner resolves competing size preferences. The data stream carries the chosen size in order with output. | The view's layout owner sets the canvas. The daemon sizes placed PTYs and replaces affected screens and history at the resize boundary. Input ownership is separate. |

See the [Rex API](https://www.superlogical.com/rex/docs/reference/api) and
[ctmux attachment leases](ctmux-protocol.md#attachment-leases).

## 2. How bytes become snapshots, deltas and events

### Rex

1. Use `session.attach` or `session.bootstrap` on the control WebSocket
   (`rex.control.v1`). Ask `data.connect` for a single-use block ticket. Open
   `/api/data` with `rex.data.terminal.v1` and exchange `HELLO` and `WELCOME`.
2. A new stream starts with a Ghostty binary snapshot (`GHOSTSNP`).
   An APC escape, `ESC _ rex1;<nonce>;<json> ESC \`, gives the geometry.
   A theme can follow. The nonce comes from `WELCOME`. Subsequent program
   bytes and in-band controls for size, theme and child exit share the
   stream. Concatenate binary messages of 1–65,536 bytes before decoding.
3. For resume, count consumed **stream bytes for this viewer** across
   connections, including the snapshot and APCs. Exclude `WELCOME` and
   unread buffered data. There is no application ACK for each frame.
   Use the latest token and exact little-endian 64-bit count. A successful
   `RESUME` rotates the token and continues at the next byte.

A fresh snapshot can contain hidden buffers. Use
`com.superlogical.terminal.format` or `rex capture` to ask for rendered text.
The [server API](https://www.superlogical.com/rex/docs/automate/server-api)
separates the data stream from RPCs and events. The data WebSocket is
uncompressed. Control can negotiate `permessage-deflate`. Rex also
[describes remote compression](https://www.superlogical.com/rex/changelog)
over SSH and built-in Tailscale. This test establishes no remote codec.

### ctmux

After protocol negotiation, `attach_session` creates a bidirectional
attachment. The [daemon read path](../ctmux/daemon/src/session.rs) feeds AVT, tracks
fragmented UTF-8, input modes, buffer switches and OSC 7501, and appends
the original bytes to the terminal's journal. `SessionEvent::Output` wakes
the [connection writer](../ctmux/daemon/src/server.rs). Each attachment
reads from its own cursor. The sequence counts **raw PTY output bytes
within this terminal incarnation**. A resize can change the screen at
the same byte offset.

| Delivery | What the client applies |
| --- | --- |
| Foreground `output` | Four-byte big-endian frame length, tag `0x01`, eight-byte big-endian start offset, up to 64 KiB of PTY data. The end is start plus payload length. |
| Optional background `screen_delta` | Tag `0x04`, raw start and end, then a shorter VT repaint. The [daemon](../ctmux/daemon/src/server/state_delivery.rs) can group safe overwrites for up to 200 ms against an acknowledged screen. Other output streams in full. A delta has no resumable interior. |
| Fresh or replacement checkpoint | Restore the grid, modes and parser from `ctmux_vt_state` plus any partial UTF-8 prefix. Pair it with history at the same sequence. Apply the checkpoint before subsequent output. The default [256 KiB checkpoint interval](../ctmux/daemon/src/main.rs) maintains a recovery point inside the daemon. A fresh attach gets current state. |
| Paged history | Show up to 64 recent logical lines / 16 KiB while fetching physical primary rows with styles and soft-wrap flags. Validate the assembled byte count, row count and hash. A delta offer can omit the preview. |

`presentation_applied` returns delivery credit for the raw range. It
doesn't prove the renderer can resume there. A client that cannot adopt
the checkpoint must discard its reconnect cursor. History pages have a
separate byte offset and a separate `history_received` acknowledgement.

**Two different deltas.** We established a baseline with one progress
paint, then repeated `\r\x1b[2KWorking NNN of 120` for 000–119.
Rex forwarded 2,760 bytes. A ctmux viewer in `state` mode received **17
VT bytes** covering `[23, 2783)`, plus a 21-byte frame header. Adding CRLF
to the same batch sent all 2,762 payload bytes. A second ctmux attachment
replayed the original bytes exactly.

A [history delta](ctmux-protocol.md#incremental-history-in-1426)
copies ranges from one verified baseline on the same transport, then
fills in literal bytes. In the 1,000-line test, 977 saved rows encoded as
105,516 canonical JSONL bytes. After ten more lines, the next manifest
reused all 105,516 bytes and needed 1,080 new bytes. Full transfer remains
available if the baseline or delta fails.

| History pages only, including framing | Compact `0x05` | Opt-in Zstandard `0x06` |
| --- | ---: | ---: |
| First 977 rows | 61,702 B | 1,382 B |
| Ten new rows | 681 B | 144 B |

The test explicitly requested both encodings locally. Clients request
Zstandard over SSH. Each page covers up to 64 KiB decoded, and the daemon
chooses the smallest eligible representation including raw `0x02`.
The repeated text compresses unusually well. See the
[varied-text measurements](rex-wire.md#history-transfers-in-ctmux-1530).

### Events have their own sequence

Both servers can forward the original OSC bytes and publish structured
status separately. [A single write with 20 reports](rex-wire.md#what-a-burst-hides)
illustrates why counting PTY reads or attachment updates misses transitions.

- [Rex control events](https://www.superlogical.com/rex/docs/reference/events)
  use connection-local `seq`. Start with the response snapshot, apply later
  events and check view revisions for overlap. Above an 8 MiB event backlog
  the server closes the control connection. Reconnect and read current state.
- [ctmux subscriptions](ctmux-protocol.md#event-subscriptions-in-1531)
  start with a scoped snapshot. A queue overflow at 256 matching events
  produces `gap` and a new snapshot. Attachments can coalesce shell state.
  The subscription carries neither PTY output nor desktop extension reports.

Neither event sequence can resume terminal bytes.

## 3. Full-screen programs and history cuts

The important switch is the terminal buffer. A TUI drawing inline still
uses the primary buffer. ctmux's `tui_hint` reports the observed switch,
and [AVT](../ctmux/daemon/src/session.rs) tracks DEC modes 47, 1047 and
1049. The tests below use 1049.

We printed 120 numbered primary lines followed by a prompt marker. We
entered the alternate screen, cleared it, printed 88 alternate rows and
a marker, then resized from 80×24 to 100×25 before leaving.

| Operation | Rex | ctmux |
| --- | --- | --- |
| Capture while alternate | Only the alternate screen. The fresh binary snapshot also contained all 120 primary markers. | Only the alternate screen. The checkpoint had both grids and the paired history described the 97 saved primary rows. The archive excluded alternate text. |
| Resize and leave alternate | In-band resize APC. All 120 primary markers returned. | Replacement checkpoint on resize. Deferred primary reflow triggers another replacement on return. All 120 markers returned. |
| `CSI 2 J` on primary, then home and print a marker | 96 numbered saved rows plus the new marker. | Same. The visible grid was erased. |
| `CSI 3 J` on primary | Saved rows disappeared. The new marker remained. | Same. History generation advanced and old history became invalid. |
| RIS (`ESC c`) | Cleared the active screen and history. | Same, with another generation change. |

**The alternate-screen exception matters.** In a separate 80×24 run,
enter alternate, issue `CSI 3 J` there and leave without resizing. Rex
returned **120** primary markers. ctmux returned **23** (98–120).
It cleared the 97 saved rows and advanced the generation while alternate
was active. The daemon clears both live and durable history and defers
rebuilding the primary emulator. The related test
`clearing_history_during_alternate_resize_keeps_the_primary_reflow_fence`
in [session.rs](../ctmux/daemon/src/session.rs) expects empty saved rows.
Changing this would affect which data survives an explicit clear.

### Long output

- Rex 1.0.1's `rex capture --help` describes about 64 MiB of scrollback
  per terminal, roughly 100,000 plain 80-column lines. Wide or styled
  content can shorten it. At 141,000 lines, `rex capture --trim` yielded
  **95,733** markers, 45,268–141,000. The fresh terminal stream contained
  the same count in 6,038,063 bytes across 93 binary messages. After another
  5,000 lines, capture contained 96,149 markers, 49,852–146,000. The
  cutoff moves with the retained content.
- [ctmux live scrollback](../ctmux/daemon/src/session.rs) is bounded by
  `min(10,000, floor(1,000,000 / columns))` physical rows beyond the grid.
  At 80 columns that is 10,000 rows, at 200 columns 5,000. Completed
  logical lines have a separate 4 MiB budget. The
  [styled transfer](ctmux-protocol.md#styled-history-published-contract-1221)
  keeps a contiguous suffix fitting 16 MiB of encoded history.
  At 141,000 lines the manifest had 10,000 rows and `truncated=true`.
  The grid had 23 numbered rows and a blank final row.
- [`ctl pane capture`](ctmux-protocol.md#pane-capture-in-1533) defaults to
  the active screen. `--lines 10000` selects at most 10,000 rows **including
  the screen**, yielding 131,001–141,000 here. It also has 1 MiB text and
  2,097,152-cell scan bounds. Its `truncated` concerns this selection.
  Rex's `format` can page a large response via `blob_read`. Neither
  operation is a query for every line ever printed.

## 4. When to replay, replace or show a gap

### After a disconnect

| Missed output | Rex Server 1.0.1 | ctmux with default journal |
| --- | --- | --- |
| Ten lines, 620 B | Exact suffix | Exact suffix |
| 1,048,576 B of redraws | Exact suffix | Exact suffix |
| 1,048,577 B | `REJECT 0x03`, fresh ticket and snapshot required | Within journal capacity |
| 4,194,304 B | Resume refused | Exact suffix |
| 4,194,305 B | Beyond the observed window | Checkpoint plus its raw suffix, `history_gap=true` |

Rex advertised **60 s** to resume after an abnormal drop. The 1 MiB
threshold was observed for this workload. Its public contract allows
backlog exhaustion. An exact count after 62 seconds failed, as did a
count off by one before expiry. In the overflow test we received
`82 03` then WebSocket close 1008. The API also specifies close 1013,
`data reconnect required`, for streams requiring a fresh start. Discard
the old decoder state when accepting a new snapshot. A normal client
close with status 1000 ends the stream.

ctmux defaults to a **4 MiB per-terminal raw journal**. A valid
`resume_attachment` token preserves attachment and lease identity during
the [default 30 s grace period](../ctmux/daemon/src/main.rs).
After 32 seconds the old token failed with `attachment_resume_rejected`.
A new attachment using the same applied offset of 6,200 replayed all 620
missed bytes with a new token and no checkpoint. This works while the
viewer has a compatible screen and the daemon still has the bytes.
An [older cursor](ctmux-protocol.md#stream-sequences) gets a paired
checkpoint and replay from its sequence. A resize or history clear can
also force replacement within the journal.

Two counterexamples explain the flags.

- **Missed bytes, intact lines.** Seed 100 numbered lines, disconnect and
  repeatedly overwrite one line. After 1,025 KiB in Rex a fresh snapshot
  had all 100 markers and the final text. After 4,097 KiB in ctmux the
  requested cursor was 6,298,694 and the journal began at 6,299,718.
  The daemon chose checkpoint 10,328,615 and sent 165,407 further bytes.
  `history_gap=true`, manifest `truncated=false`. All 100 markers and the
  final text survived. Checkpoint placement varies with PTY reads.
- **Missing old rows, intact bytes.** After 12,000 lines (744,000 B) a
  fresh ctmux attach got 10,000 saved rows, `history_gap=true` and
  `truncated=true`. An attach from byte zero in the same session replayed
  all 744,000 bytes exactly, with no checkpoint and `history_gap=false`.
  The raw journal can still reproduce the stream for a compatible renderer.

A connected slow viewer is another case. We paused application reads
during an 8 MiB overwrite burst. The Rex data socket eventually delivered
all 8 MiB in this test. Withholding ctmux presentation ACKs stopped delivery
at 262,144 raw bytes in this run. The PTY kept advancing. Once the viewer
acknowledged pending frames, it received a checkpoint and caught up.
Neither observation establishes a general connected-client buffer limit.

### What the user sees

| Surface | Behavior |
| --- | --- |
| Rex | The API specifies resume or fresh state. The trimmed capture started directly at the oldest retained line. The [iOS 1.0.0 notes](https://www.superlogical.com/rex/changelog) describe dimming, a reason, retry and continued scrolling while disconnected. We could not verify an eviction marker or gap banner in the native clients. |
| ctmux desktop | [Checkpoint handling](../apps/desktop/src/features/attachment/useAttachment.ts) shows the live screen while syncing. [Status details](../apps/desktop/src/components/status/statusItems.ts) distinguish an unresolved **HISTORY GAP** from **Older lines unavailable** after a successful sync of a truncated window. A successful complete replacement can clear a replay gap. |
| ctmux TUI | The [pane](../ctmux/terminal/src/pane.rs) reports syncing or incomplete history. [Copy mode](../ctmux/terminal/src/copy.rs) can show **Snapshot incomplete**. |
| ctmux archive | The [archive viewer](../apps/desktop/src/components/sessions/ArchivePane.tsx) keeps a pane-wide warning across pages. The archive flag does not locate the missing interval. |

The [desktop repair loop](../apps/desktop/src/features/attachment/HistoryRecovery.ts)
allows extra time for large downloads and requests a replacement checkpoint
up to three times, with delays of 0, 1 and 5 seconds. Live screen traffic
alone cannot complete a history transfer.

## 5. Memory, disk and remote hosts

### Rex

The server holds the live terminal. A new client can recover its retained
scrollback from a new stream. The same model applies on a
[remote Rex host](https://www.superlogical.com/rex/docs/linux/remote-access).
A disconnected client can still display some previous state, but the
published behavior does not establish how much it caches on disk.

In our private server state directory, `servers/<id>/snapshot/snapshot.db`
was SQLite with `meta`, `sessions` and `blocks` tables and a live WAL.
Large captures produced temporary blob files. After 146,000 lines we
stopped the server cleanly, restarted it on the same state directory and
opened the same session ID. Both capture and a fresh data stream contained
**zero** of the old markers. This matches the
[server release notes](https://www.superlogical.com/rex/changelog?platform=server).
[Session restore](https://www.superlogical.com/rex/docs/features/session-restore)
can restart a trusted program or open a shell in the saved directory.
A program may reconstruct its own conversation or display independently.

### ctmux

| Owner | In memory | On disk |
| --- | --- | --- |
| `ctmuxd` on the shell host | PTY, AVT buffers, raw journal, checkpoints, history, pending evictions. Each attachment can pin one history transfer with a two-minute idle expiry and retain a verified baseline. | In the ctl data directory, `ctmux/workspaces/<key>.history/journal.sqlite3` commits workspace and row updates together. [JSONL segments](../ctmux/daemon/src/history_store/segments.rs) hold finalized rows and a replaceable tail. |
| Desktop on the viewing host | xterm.js scrollback, checkpoint, pending sync and output arriving during sync. | [Per-pane cache](ctmux-workspace.md#local-terminal-persistence) under `ctmux/desktop/sessions`. `current.json` commits screen and file ranges, `rows-*.jsonl` holds verified styled rows, `history-*.jsonl` holds interim lines. Saved archives are separate. |
| `ctl` TUI on the viewing host | Current model and a bounded copy/scrollback view. | When a [cache key](../ctl/cli/src/commands.rs) is available, [JSONL snapshots and presentations](../ctmux/client/src/history_cache.rs) live under `ctmux/tui/history`. Keys use a local endpoint or verified remote ID. |

For a [persistent SSH session](ctl-protocol.md#remote-command) the remote
daemon keeps the same store on the remote account. The local viewer can
also retain terminal content. The desktop [keys the target](../apps/desktop/src/features/targets/targets.ts)
by local identity, saved host ID or SSH destination, then distinguishes
sessions and panes. Plain SSH alone does not provide ctmux persistence.
[Client disk quotas](../README.md#client-history-disk-limits) are optional
and off by default. They govern client files independently of daemon limits.

A [desktop restart](ctmux-workspace.md#local-terminal-persistence) can show
a saved preview while requesting authoritative state. It may reuse an
exact match. Otherwise it validates the new rows, replays intervening
output and checks the resulting screen and sequence before committing.
Clear, generation change, an empty history or rewind invalidates the old
preview. A disk preview alone cannot establish a safe live cursor.

### Why a ctmux archive can have a hole in the middle

1. The [workspace checkpoint](../ctmux/daemon/src/session/workspace.rs)
   budgets up to 2 MiB of recent primary rows per pane, sharing 24 MiB
   across panes. Separately, [pending evictions](../ctmux/daemon/src/session/durable_history.rs)
   have a 2 MiB per-pane memory budget. Their row positions advance even
   when the queue drops older rows.
2. The [workspace runtime](../ctmux/daemon/src/workspace_runtime.rs) batches
   dirty saves on a five-second interval and compacts on a one-minute
   interval. [SQLite](../ctmux/daemon/src/history_store.rs) bounds queued
   events per log at 16 MiB. Finalized rows rotate through an active and
   previous 8 MiB segment per log. These limits measure different encodings.
3. [Archiving](ctmux-protocol.md#read-only-archives-in-1425) commits current
   state and reads segments, pending events and the current tail. The
   daemon divides a 96 MiB row assembly budget across panes, breaks soft
   wraps across missing positions and returns styled logical lines as
   `.jsonl.zst`. The desktop can fall back to its local cache.

We archived at 12,000 lines, then printed through 141,000. Both runs
finished with the same 10,000-row live scrollback.

| When we requested archives | Numbered lines in the final archive | Archive `history_gap` |
| --- | --- | --- |
| Once after the remaining burst | **23,397** covering 1–1,977 and 119,581–141,000 | true |
| Every 10,000 additional lines and at the end | **141,000** covering 1–141,000 | false |

In the first run the initial save had recorded 1,977 evicted rows.
Each subsequent plain 60-byte row cost `2 × 60 + 64 = 184` bytes in the
pending queue. Only 11,397 evictions fit before the next save. Add 10,000
saved rows and 23 visible numbered rows to get 23,397. The two runs
isolate a save-timing effect. Longer streams can also hit disk rotation
or export limits.

A [cold start](daemon-hotreload.md#recover-sessions-on-startup) restores
the retained window into a fresh shell. The raw sequence starts over.
In a separate run after 146,000 lines the restored session had the same
ID. A 10,000-row capture held 9,996 old markers plus recovery and shell
output. Archives before and after restart each held 28,397 markers with
a gap. A compatible Unix hotreload can preserve the original PTY.

## Goal for this version

**Converge on the daemon's current terminal state.** Once output and
resizes settle and the connection is healthy, a recovered viewer should
match a fresh attachment to the same terminal. Compare the active buffer,
grid, cursor, modes and the requested portion of primary scrollback.
[Proposal 0023](proposals/0023-on-demand-scrollback.md) allows different
viewers to [request different depths in ctmux 1.5.36](ctmux-protocol.md#on-demand-scrollback-in-1536).
The measurements above use the earlier full-window behavior. Clients can skip intermediate
redraws. Seeking to arbitrary past states and preserving every evicted
row are outside this goal.

1. Resume from a compatible applied cursor when that is cheap. If the
   baseline is uncertain or the viewer falls too far behind, use a
   [fresh checkpoint](ctmux-protocol.md#checkpoints) and its paired
   history. Apply subsequent output in order. Never skip straight to a
   later byte offset without the state that makes it meaningful.
2. Show the live screen while history catches up. Ignore stale transfers
   after a resize, clear or newer checkpoint. Replace cached rows with
   the verified window and account for output received during the transfer.
   A complete window can legitimately have `truncated=true`.
3. Distinguish verified history from history installed at the current
   screen position. [Proposal 0022](proposals/0022-terminal-sync-events.md)
   describes the event boundaries and how to reject late completions.
   Recovery after retry exhaustion is a separate question.

The two 141,000-line runs above can both meet the live convergence goal
despite their different archives. A missing row **inside** the requested
window, a stale alternate screen or cleared rows reappearing from cache
would each fail it. Archive completeness and the meaning of an explicit
alternate-screen clear are separate product decisions.

## Method and limits

We used the [Linux amd64 Rex artifact](https://blob.superlogical.com/download/rex/stable/fd6318a2a8b1aeb29f554dc25d55aaaa8febbdb0/rex-linux-amd64.tar.gz)
verified against the stable release manifest, plus matching local ctmux
binaries. Start each server with a new state directory and private socket.
Use an 80×24 raw PTY child. For each line write `M`, a seven-digit decimal
number starting at 1, 52 dashes and CRLF (62 bytes). For replay pressure,
abruptly drop a caught-up viewer and emit 64-byte records of carriage
return and 63 printable bytes with no line feeds. Resume after the server
has processed the output. Check a fresh capture independently. For the
single-byte threshold tests append one printable byte to the power-of-two
burst.

Payload measurements exclude framing unless specified. A marker found
inside a Ghostty snapshot indicates presence only. We used capture to
check visibility and ordering. The local tests did not measure a real
SSH or Tailscale link, private native client storage or power-loss recovery.
