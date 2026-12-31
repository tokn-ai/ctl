# How Rex and ctmux move a live pane

Both servers can move a running terminal without losing its ID, process,
output, or pending approval. **Rex and ctmux 1.5.32 both place a terminal
beside a specific pane in one operation.** In the four-pane test below,
the new ctmux request and reply took 386 bytes, down from 4,145 bytes
for the three operations required in 1.5.31.

## Move tests below the app log

We started four terminals on one host. The tests reported a pending
permission request through OSC 7501. We moved just that terminal and
checked its PID and the approval again.

```text
             Before                     After
             ┌────────┬───────┐         ┌────────────────┐
dev          │ editor │ tests │         │ editor         │
             └────────┴───────┘         └────────────────┘
             ┌────────┬────────┐        ┌────────┬────────┐
logs         │ app log│ db log │        │ app log│        │
             │        │        │        ├────────┤ db log │
             │        │        │        │ tests  │        │
             └────────┴────────┘        └────────┴────────┘
```

In **Rex**, `dev` and `logs` were windows of one session. We sent
[`session.move_block`](https://www.superlogical.com/rex/docs/reference/api#sessionmove_block)
with the tests' block ID, the app log's ID as the anchor, and
`direction=vertical`, `side=after`, `ratio=0.5`. The session revision went
from 7 to 8. Tests had focus in the source window, and focus followed
them in the destination. A second client saw one view change.

In **ctmux 1.5.31**, `dev` and `logs` were separate sessions with one view each.
The [existing operations](ctmux-protocol.md#sessions-views-and-terminals)
gave us the same final layout.

1. `ctmux promote "$tests_id" --name staging` moved tests into a new session.
2. `ctmux merge staging logs` removed `staging` and placed tests to the
   right of the **entire** logs layout.
3. A protocol-level `update_view` using the revision from the merge put
   tests below the app log. This operation can rearrange the destination
   only after it owns all three terminals.

A terminal subscription followed tests through both moves. A `dev`
subscription reported removal with reason `moved`. A `logs` subscription
received a full entry with the outstanding approval. If the caller stops
after step one, everyone still sees the temporary session.

With **ctmux 1.5.32**, we used one `edit_pane` with `side=below` and
`percent=50`. The equivalent CLI command is

```sh
ctmux move-pane "$tests_id" --below "$app_log_id"
```

The same shell PID and pending approval survived. A host observer saw one
`terminal_moved` followed by two `view_changed` events. Each session changed
once. No intermediate session appeared.

## What crossed the wire

We measured the move twice and got the same byte counts in both trials.
The caller and observer used separate connections.

| Operation | Caller request | Caller reply | Second client's events |
| --- | ---: | ---: | ---: |
| Rex move | 306 | 193 | 200 |
| ctmux promote | 101 | 646 | 515 |
| ctmux merge | 69 | 1,470 | 347 |
| ctmux update view | 391 | 1,468 | 166 |
| **ctmux 1.5.31 total** | **561** | **3,584** | **1,028** |
| **ctmux 1.5.32 move** | **181** | **205** | **512** |

The caller exchanged **499 B with Rex**, **4,145 B with ctmux 1.5.31**
and **386 B with ctmux 1.5.32**. Rex returned the changed split IDs and
revision. The earlier ctmux workflow returned a whole view three times.
The new receipt contains the terminal, destination session and view IDs,
and revision. The request used stable IDs on unleased views. Optional
revision guards and attachment tokens add bytes.

A second client that needs current geometry still has to fetch it. The
Rex observer fetched one session view. The ctmux observer subscribed to
`status,layout` on the host and fetched both surviving views by session ID.
The older workflow delivered two moves and four view revisions. Neither
observer downloaded PTY output or history.

| Observer | Events | Refresh requests | Refresh replies | Total |
| --- | ---: | ---: | ---: | ---: |
| Rex | 200 | 129 | 2,190 | **2,519 B** |
| ctmux 1.5.31 | 1,028 | 144 | 2,104 | **3,276 B** |
| ctmux 1.5.32 | 512 | 144 | 2,103 | **2,759 B** |

Moving directly saved about 91% of the ctmux caller's traffic and 16% of
the observer's traffic including refreshes. The two view replies accounted
for most of the observer's bytes.

## A running terminal can have no pane

Rex tracks session membership separately from placement. Its
[`session.view`](https://www.superlogical.com/rex/docs/reference/api#sessionview)
describes windows, layers, splits and focus.
[`session.list_blocks`](https://www.superlogical.com/rex/docs/reference/api#sessionlist_blocks)
also finds detached blocks. In the test server's SQLite snapshot,
`sessions.layout` held the window layouts. Each row in `blocks` had its
own `session_id` and `placement`.

| Action on Rex Server 1.0.1 | Observed result |
| --- | --- |
| [Detach a block](https://www.superlogical.com/rex/docs/reference/api#sessiondetach_block) | It disappeared from the window. Capture and status still worked by ID. Detaching again left the revision unchanged. Placing it beside a new anchor preserved output and did not take focus. |
| Detach the final block | The window disappeared. The session stayed listed with zero windows. Creating another detached block left the view revision unchanged. |
| [Close with undo](https://www.superlogical.com/rex/docs/reference/api#clientundo_close) | Both clients lost the block from their lists. Its process kept running. Only the caller could restore the original split, block and process. In separate trials, leaving the session freed it immediately, and waiting 60 seconds ended it and emitted `block_closed`. |
| [Transfer a window](https://www.superlogical.com/rex/docs/reference/api#sessiontransfer_window) | The source reported `block_closed` and the destination reported `block_created`. The window, split and block IDs, PID and earlier output survived. A close event in one session alone cannot establish process exit. |

Placement and sizing are independent, too. Two clients requested 111×27
and 82×22 cells for one block. The first client's size survived floating
and detaching it. When the second client [took ownership](https://www.superlogical.com/rex/docs/reference/api#sessionown_block),
the still-detached PTY adopted 82×22. The second client also saw the
floating layer's fractional bounds in the shared view.

ctmux 1.5.32 keeps one view per session. Its [layout](ctmux-protocol.md#pane-placement-and-undo-in-1532)
can have a tiled grid, a stack of floating terminals and a list of detached
IDs. All three groups count toward membership and remain available to
status and presence subscriptions. A session with no visible rectangles
still appears in `list`. A detached terminal retains its PTY size until
placed again. Floating bounds use integer canvas percentages.

Closing a desktop tab disconnects only that client. `detach-pane` hides
a terminal for everyone and leaves it running indefinitely. `close-pane`
removes it from the public session and gives the caller a single-use
ticket to restore it within 60 seconds. If the surviving split changed,
undo returns a detached member. `kill-terminal` ends the process immediately.

## Reconnect and cold restart

In a separate test we sized two PTYs to 40×24 and 39×24 cells. Each
program wrote 1,000 distinct short rows. One then reported a pending
approval. We read the output from fresh clients, stopped each server with
SIGTERM and started it again with the same data directory.

| Readback per terminal | Rex 1.0.1 | ctmux 1.5.31 |
| --- | ---: | ---: |
| Fresh client, server still running | 1,000 rows | 1,000 rows |
| Fresh client after cold restart | 0 marked rows | 1,000 marked rows |

Both restored the IDs and layout, started fresh shells for these test
programs, and cleared the approval. We used `rex capture` and the ctmux
`archive_session` protocol operation. We also repeated the Rex test with
a detached terminal. Its detached placement survived the restart. Its old
rows did not appear in capture. These are readback results for ordinary
programs without a [resume rule](https://www.superlogical.com/rex/docs/features/session-restore).
See [ctmux recovery and hotreload](daemon-hotreload.md#recover-sessions-on-startup)
for the separate case of replacing a daemon while processes keep running.

We repeated the placement check with ctmux 1.5.32. One session had a
grid, a floating pane and a detached member. The other had only a detached
member. Both layouts survived SIGTERM and cold startup. We docked the
two detached terminals and confirmed the old approval had cleared.
A [separate integration test](../ctmux/daemon/tests/hotreload.rs) checks
the PID, floating and detached membership, and history across live daemon
replacement, followed by recovery with fresh shells.

## Test scope

Linux, 30 December 2026. We used Rex Server 1.0.1 (`fd6318a2`, API
revision 31), ctmux at `4e132da0` (contract 1.5.31, build 31) and the
development build of ctmux 1.5.32 (build 32) on private Unix sockets.
The ctmux build used the terminal workspace crates and repository-locked
dependency versions. Rex's running server supplied
its version-specific API reference at `/llms.txt`. That version used
`undoable: true`. The online reference describes a duration field.

Wire counts include uncompressed WebSocket framing and client masks or
the four-byte ctmux length prefix. They exclude handshakes, subscription
setup, unrelated events, SSH, transport overhead and rendering. The caller
column excludes unsolicited notifications. IDs, labels, revisions and
batching can change the counts. See the [wire comparison](rex-wire.md)
for status events, screen output and history transfers.
