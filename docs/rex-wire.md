# Rex and ctmux on the wire

For automation, the key difference is **which changes a client sees**.
Rex sent a program event for each report. A ctmux attachment receives the
latest shell state. The [ctmux 1.5.31 event stream](#event-subscriptions-in-ctmux-1531)
delivers individual changes and starts with a snapshot of pending work.
Both terminals stream the original bytes to a foreground viewer. See the
[architecture comparison](rex-comparison.md) for how each server organizes
sessions and panes. The [PTY and history comparison](rex-pty.md) tests
where each stream can resume and which rows survive a history cut.

## One progress change

We varied the progress value in `state=working:id=job00:progress=21`
using [OSC 7501](program-status.md) and BEL, with job IDs from `job00`
through `job63`. The table counts **server-to-client metadata bytes only**,
including framing. In the first four rows, both servers also forwarded
42 bytes of terminal output in a separate frame, 44 bytes in Rex or 55
in ctmux.

| Workload | Rex Server 1.0.1 | ctmux 1.5.29 |
| --- | ---: | ---: |
| Update the only job | 493 | 679 |
| Update one of 16 jobs | 494 | 1,384 |
| Update one of 64 jobs | 494 | 3,641 |
| Repeat the most recent report unchanged | 494 | 0 |
| Update one of 16 jobs, each with a 128-byte message | 632 | 3,642 |

Rex's [status event](https://www.superlogical.com/rex/docs/reference/events)
replaces **one record**. The JSON envelope identifies the session, block,
creator and event. The payload includes a reason, job ID and record with
a timestamp and process owner. Clearing all 64 jobs sent one 859-byte
removal event listing their IDs. A second client with only a control
connection received status events without terminal output.

ctmux's [`shell_state_changed`](ctmux-protocol.md#shell-awareness)
replaces **the whole shell state**. It includes the shell capabilities,
directory, process, prompt, visibility flags and all program records. In
this run the 64-job update cost 3,696 bytes downstream and 51 bytes in
return for the output acknowledgement. Rex sent 538 bytes downstream.
The [daemon](../ctmux/daemon/src/session/program_status.rs) skips an
identical report for the newest record. Repeating an older record can
still change the order.

## What a burst hides

We sent 20 reports for `app=build`, with progress increasing from 10 to 29.
Each test used the same 860 bytes of terminal output. The table excludes
that output and its acknowledgements.

| Delivery | Rex 1.0.1 | ctmux 1.5.29 attachment | ctmux 1.5.31 subscription |
| --- | ---: | ---: | ---: |
| One write | 20 events, 10,298 B | 1 snapshot, 682 B | 20 events, 3,854 B |
| Wait for each update before sending the next | 20 events, 10,298 B | 20 snapshots, 13,640 B | 20 events, 3,854 B |

The subscription received all 20 progress values in order, with sequence
numbers 4 through 23 after the three initial frames. The table counts
only the updates.

In a separate write Rex and the ctmux subscription delivered **working →
blocked → clear approval → done → idle**. The ctmux attachment delivered
`idle` and `completion_count: 1`. That counter tells a viewer a result
occurred. A script cannot recover the approval request from that snapshot.

The [daemon](../ctmux/daemon/src/session.rs) publishes shell state at the
end of a PTY read. The [attachment writer](../ctmux/daemon/src/server.rs) can also
combine pending snapshots. PTY reads can split or join writes, so the
burst result depends on scheduling.

## Screen output and input

Rex shares a JSON control WebSocket across blocks. Each displayed terminal
has a separate binary WebSocket that starts with a Ghostty snapshot, then
carries raw output and occasional Rex control sequences. ctmux interleaves JSON and
[binary output frames](ctmux-protocol.md#raw-output-and-history-frames-in-1424)
on an attachment. Each raw output frame adds 13 bytes for length, tag and
start offset. Rex added 2 or 4 bytes in the small examples below.

| Traffic | Rex | ctmux |
| --- | ---: | ---: |
| 1 byte of output | 3 B down | 14 B down + 49 B up |
| 4,096 bytes of output | 4,100 B down | 4,109 B down + 51 B up |
| 100 progress redraws in one write, 1,600 bytes | 1,604 B down | 1,613 B down + 51 B up |
| Same redraws with ctmux background delivery | 1,604 B down | 31 B down + 52 B up |
| Type one `x` | 226 B up + 70 B down | 33 B up |
| Send 1,024 `x` characters in one request | 1,249 B up + 73 B down | 4,125 B up |

The probe acknowledged each ctmux output frame. Real clients can combine
[acknowledgements](ctmux-protocol.md#presentation-flow-control). Rex uses
no per-frame application acknowledgement here. Input used
`com.superlogical.terminal.write` with a text string and a response in Rex.
ctmux encodes input as a JSON array of byte values. Each `x` becomes `120`
plus a separator, which explains the cost for a large paste.

For the redraw test, the viewer had applied `Build 1234` at row 1, column 1.
Each redraw positioned the cursor there and printed `Build`, a space and
a four-digit number from `0000` to `0099`. In opt-in
[`state` mode](ctmux-protocol.md#styled-screen-updates-in-1428), ctmux
sent a 21-byte header and just `ESC[1;7H0099`. This requires a confirmed
starting screen. After clearing the screen, the first paint streamed in
full to establish that baseline. OSC 7501 still went through in full.

## Layout and history

**Move one pane between layouts.** Placing a running job below a specific
log pane took one Rex call (499 B), three operations in ctmux 1.5.31
(4,145 B) and one in ctmux 1.5.32 (386 B). The
[four-pane test](rex-panes.md#what-crossed-the-wire) separates the caller's
requests and replies from the cost of refreshing a second client.

**Zoom one of two panes.** A second Rex client got a 200-byte
[`session_view_changed` event](https://www.superlogical.com/rex/docs/reference/api)
with the new revision. Fetching the current `session.view` cost another
129 bytes up and 1,390 down. A client can skip obsolete revisions. The
second ctmux viewer received the complete 1,118-byte `view_snapshot`
immediately. These figures cover layout only. The ctmux geometry change
also triggered a separate screen checkpoint. On the initiating attachment
we saw the same view revision twice, once as the reply and once as a push.

**Refresh 1,000 lines.** At 80 by 24 cells, we printed `row00001` through
`row01000`, each followed by a space, 51 `x` characters and CRLF. We
counted screen and history frames downstream, excluding tickets, control
events and handshakes.

- Opening a fresh Rex data stream transferred about 64,244 bytes including
  the initial resize. All 1,000 row markers were present.
- Requesting a ctmux checkpoint transferred 6,481 bytes with the screen,
  a 64-line preview and a manifest. Fetching the two history
  pages brought the total to 112,099 bytes. Each of the 977 scrollback
  rows occupied 108 bytes in this example, including padding to 80 columns
  and the JSONL fields. The full transfer includes the previewed rows.
- After verifying that history and appending ten more lines, a new ctmux
  checkpoint and [incremental history](ctmux-protocol.md#incremental-history-in-1426)
  took 3,761 bytes. The client copied 105,516 bytes locally and fetched
  1,080 literal bytes. The reconstructed content matched the manifest hash.
  Opening another fresh Rex data stream transferred 64,873 bytes.

**Resume after a brief disconnect.** Both servers replayed exactly the
620 missed bytes. Including output framing that was 624 bytes for Rex
and 633 for ctmux, excluding reconnect messages. Rex resumed its data
stream by token and byte count. ctmux resumed the attachment at its
applied output offset while the journal still covered it. A fresh
snapshot, a history delta and replay of missed output are distinct costs.

### Where the 112,099 bytes went

The full ctmux refresh transferred **47,855 bytes more than Rex** (74.5%).
This cost applies when the viewer downloads all the history. A subscriber
watching status alone can skip the screen, preview and history entirely.

| Part of the ctmux refresh | Calculation | Bytes |
| --- | --- | ---: |
| Text above the screen | 977 rows × 60 ASCII characters | 58,620 |
| Spaces to the right of that text | 977 rows × 20 cells | 19,540 |
| JSON fields, delimiters and newline | 977 rows × 28 bytes | 27,356 |
| Two history page headers | 2 × 51 bytes | 102 |
| Preview in the checkpoint | 64 trimmed lines as a JSON array | 4,033 |
| Rest of the checkpoint | Screen, manifest, other fields and framing | 2,448 |
| **Total** | | **112,099** |

The final CRLF left a blank row under 23 lines on screen. The other 977
lines each became a [physical row](../ctmux/core/src/history.rs). The
[encoder](../ctmux/daemon/src/history_snapshot.rs) serialized each one
as `{"text":"…","wrapped":false}` followed by LF. This example had no
style spans. Padding and repeated JSON alone used 46,896 bytes. The
[preview](../ctmux/daemon/src/server.rs) repeats recent text so users can
scroll before the full download finishes.

**Compression in Rex.** The 64,244-byte sample was an uncompressed Ghostty
snapshot and resize message on a local data WebSocket. All 1,000 row
markers were readable directly. Rex Server 1.0.1's API reference distinguishes
this stream from the control WebSocket, which offers `permessage-deflate`.
The [Rex changelog](https://www.superlogical.com/rex/changelog) also
describes compression over SSH and built-in Tailscale without identifying
the codec. We did not measure those remote paths.

**A ctmux compression experiment.** Reconstructing the 105,516
bytes of JSONL produced the original manifest hash. Compressing the two
pages independently with Zstandard 1.5.7 at level 3 gave a combined 1,246
bytes. Replacing the 51 repeated characters per line with varied
alphanumeric text gave 40,945 bytes. Both decoded byte for byte. These
are offline page sizes, excluding framing and the checkpoint. The first
sample is unusually repetitive.

### History transfers in ctmux 1.5.30

We repeated the 80×24 test against a development daemon with each
[history encoding](ctmux-protocol.md#compact-history-pages-in-1530).
The [protocol fixture](../ctmux/proto/src/server_frame/history.rs)
reproduces the two pages for the repeated-text case. For the second
input we kept the row numbers and replaced each run of 51 `x` characters
with 51 alphanumeric characters generated by Python's `Random(7501)`
using `choices(ascii_letters + digits, k=51)` once per row.

| Input | Contract and encoding | Checkpoint | Two pages including headers | Total bytes |
| --- | --- | ---: | ---: | ---: |
| Repeated | 1.5.29 raw | 6,481 | 105,618 | 112,099 |
| Repeated | 1.5.30 compact | 6,481 | 61,702 | 68,183 |
| Repeated | 1.5.30 Zstandard | 6,481 | 1,382 | 7,863 |
| Varied | 1.5.29 raw | 10,011 | 105,618 | 115,629 |
| Varied | 1.5.30 compact | 10,011 | 61,702 | 71,713 |
| Varied | 1.5.30 Zstandard | 10,011 | 40,903 | 50,914 |

Compact rows saved **43,916 bytes** on either input by encoding padding
and wrapping in two bytes and omitting repeated JSON fields. The original
refresh came within 3,939 bytes of the local Rex sample. The checkpoint
still includes the preview. Its size also depends on the visible text.

For the Zstandard rows we sent the same opt-in request used over SSH
through a local socket. The daemon used level 1 independently on each
page. All six downloads reproduced the 105,516 original bytes for their
respective inputs, including their manifest hashes. The
[daemon traffic tests](../ctmux/daemon/tests/traffic.rs) also cover style
spans and incremental transfers. These figures measure application bytes
before SSH framing and transport compression.

## Event subscriptions in ctmux 1.5.31

A script can now run [`ctmux events SESSION --json`](program-status.md#watch-live-activity)
to receive an initial snapshot and changes. A terminal watcher follows its
ID through a move. A session watcher sees it leave. A host watcher sees
both its old and new session assignments. The daemon publishes each
accepted status change before coalescing updates for attached viewers.

We repeated the one-record test with a single-terminal session. The
program seeded `job00` through `jobNN` at 20% before subscription, then
updated `job00` to 21%, repeated it and cleared all records. We took
differences of [`sent.event.bytes`](ctmux-local-control.md#data-frame-statistics-114)
between stages. These numbers include the four-byte length prefix on each
server frame. They exclude the handshake and opening request.

| Reports | Initial snapshot, 3 frames | Update one | Repeat | Clear all |
| --- | ---: | ---: | ---: | ---: |
| 1 | 386 B | 191 B | 0 B | 147 B |
| 16 | 1,091 B | 191 B | 0 B | 267 B |
| 64 | 3,347 B | 191 B | 0 B | 651 B |

The initial snapshot in this run used the session name `jobs` and 36-byte
session and terminal IDs. The live update had sequence 4. The terminal ID
routes it within a multi-terminal subscription. The completion counter stays
at zero for progress reports.

```json
{"type":"event","seq":4,"event":"program_status_changed","terminal_id":"00000000-0000-0000-0000-000000000001","record":{"id":"job00","state":"working","progress":21},"completion_count":0}
```

With 64 reports, the earlier Rex update cost 494 B and ctmux's full
shell-state update cost 3,641 B. The 191 B figure applies to an independent
metadata subscriber. An attached viewer still gets its normal screen and
shell state. A brief burst can cost more on a subscription because it
preserves intermediate changes. See [what a burst hides](#what-a-burst-hides).

We also stopped reading from a CLI pipe while a job sent 12,000 progress
changes and then requested approval. A second watcher saw the pending
approval in its initial snapshot. On resuming, the first reader received
[`gap` and replacement snapshots](ctmux-protocol.md#event-subscriptions-in-1531)
and recovered the same records. The queue bounds memory per reader.
It can lose intermediate transitions during sustained overload.

### Following a hidden approval

On Rex Server 1.0.1 we detached a running block with
[`session.detach_block`](https://www.superlogical.com/rex/docs/reference/api).
It disappeared from the view and remained in `session.list_blocks`.
A [session event watcher](https://www.superlogical.com/rex/docs/reference/events)
received the approval request while detached. A second watcher started
during the wait first saw the approval's removal. A separate
`program_status` call found the pending request. In the ctmux trial the
late watcher received the blocked record in its initial snapshot.

We also read the same unchanged status ten times. Running ten separate Rex
CLI clients produced 20 connection events (6,930 bytes) on a session watcher.
Ten reads inside a single Lua invocation produced two (693 bytes). These
counts measure newline-delimited CLI output, separate from the frame sizes
above. In ctmux, `state` queries and `events` watchers create no viewer
presence. A watcher can opt into layout revisions and attachment counts.

## Pane capture in ctmux 1.5.33

An event subscriber can read the prompt for one terminal when it requests
input. [`capture_pane`](ctmux-protocol.md#pane-capture-in-1533) returns a
single JSON reply. The daemon reads the rendered rows directly, without
sending an attachment checkpoint, a history page or a stream of PTY bytes.

We filled an 80 × 24 terminal with 1,000 numbered lines. Each was 60 ASCII
digits followed by CRLF at the PTY. The final newline left the bottom row
blank. We requested the same 36-byte terminal ID at output offset 62,000
with soft-wrap joining off. Request and reply sizes include the four-byte
frame lengths. Text size counts UTF-8 bytes after JSON decoding.

| Selection | Rows returned | Text | Request | Reply |
| --- | ---: | ---: | ---: | ---: |
| Active screen | 23 | 1,402 B | 76 B | 1,776 B |
| `--lines 1` | 1 | 60 B | 86 B | 410 B |
| `--lines 10` | 10 | 609 B | 87 B | 969 B |
| `--lines 100` | 100 | 6,099 B | 88 B | 6,550 B |
| `--lines 1000` | 1,000 | 60,999 B | 89 B | 62,352 B |

For ten rows the reply adds 360 bytes, including IDs, geometry, sequence,
flags, framing and nine extra bytes for JSON-escaped line breaks. Each new
connection also exchanged a 326-byte handshake and 726-byte acceptance
with the full build 33 offer and client name `ctmux`. For an agent watching
for a prompt, keeping an event subscription open and capturing on demand
avoids repeating that exchange on every poll.

## Pane input in ctmux 1.5.34

[`ctl pane send`](ctmux-protocol.md#pane-input-in-1534) makes one request
on a fresh connection. The daemon writes to the PTY and returns the
terminal ID and byte count. There is no attachment, checkpoint or history
transfer. The table uses a 36-byte terminal ID. Frame sizes include the
four-byte length prefix and exclude connection setup.

| Input | PTY bytes | Request | Receipt |
| --- | ---: | ---: | ---: |
| `--key Ctrl+C` | 1 | 93 B | 107 B |
| `'cargo test' --enter` | 11 | 99 B | 108 B |
| `'cargo test' --enter --if-idle` | 11 | 114 B | 108 B |
| 1 KiB of ASCII via `--stdin` | 1,024 | 1,111 B | 110 B |
| 64 KiB of UTF-8 via `--stdin` | 65,536 | 65,623 B | 111 B |

Unescaped text adds 87 bytes of request framing and metadata. JSON
represents carriage return as `\r` and Ctrl+C as `\u0003`. The 64 KiB
limit applies to decoded bytes. In the worst case, 65,536 NUL bytes fill
a 393,303-byte request.

Each invocation also exchanged a 333-byte handshake and a 735-byte
acceptance. The full `cargo test` write therefore used 1,275 bytes.
Send text and Enter together to save a second connection. Use a regular
attachment for interactive typing.

## Measurement scope

The baseline was measured on Linux on 29 December 2026 with Rex Server 1.0.1 (API revision
31, [server API](https://www.superlogical.com/rex/docs/automate/server-api),
`GET /llms.txt` on the tested server) and a release build of `ctmuxd`
from `d9717924` (contract `1.5.29`, build 29) using Rust 1.97 nightly
and the repository's locked dependency versions. The history and event follow-ups used
development builds of `ctmuxd` (contracts `1.5.30`, build 30 and `1.5.31`,
build 31) with Rust 1.99.0. The pane capture measurement used `ctmuxd`
contract `1.5.33` (build 33) and `/bin/sh` printing `%060d\n` for 1 through
1,000. The input measurements used `ctl` and `ctmuxd` with contract
`1.5.34` (build 34), daemon frame counters and a raw Python PTY reader
checking delivered bytes. All runs used isolated local Unix sockets. For paired comparisons,
a Python process wrote identical bytes to each raw PTY. The probes counted
application frames including [WebSocket framing](https://www.rfc-editor.org/rfc/rfc6455#section-5.2)
and client masking or the ctmux length prefix. Byte counts vary with
sequence numbers, timestamps, process metadata, batching and terminal
contents. Connection setup is counted only where explicitly stated. The
measurements exclude idle traffic, SSH, TLS, TCP and desktop rendering.
These results do not measure CPU, memory use or latency.
