# ctmux-client

Client library for persistent ctmux terminal sessions and views.

`session::SessionClient` provides typed list, create, terminate, and attach
actions on a selected transport. `AttachmentControl` queues lease and detach
requests; authoritative outcomes arrive through the controller's event stream.

### Choosing how to take input

For an agent, open a viewing attachment with `request_input_lease: false`.
Choose one operation when ready to write.

| Goal | `AttachmentControl` call |
| --- | --- |
| Take a free input lease without disturbing another writer | `control.request_lease(LeaseKind::Input).await?` |
| Take lasting control, or reclaim input you lent | `control.acquire_input().await?` |
| Borrow until 30 seconds after the last user input | `control.borrow_input(BorrowTimeout::IdleMs(30_000)).await?` |
| Borrow for at most 60 seconds from grant | `control.borrow_input(BorrowTimeout::DurationMs(60_000)).await?` |
| Give input back early | `control.release_lease(LeaseKind::Input).await?` |

Keep draining `AttachmentEvent` and acknowledging presentation events.
Wait for `LeaseStatus` on `LeaseKind::Input` with `owned_by_client` before
writing. The first reply can have `input_control.pending.by_client` while
the previous writer has five seconds to decline. A refusal or timeout
appears in `input_control.outcome`. Stop sending when ownership ends.
Use `control.input(bytes)` for user or agent input and
`control.terminal_reply(bytes)` for automatic replies. A renderer with
its own queue should preserve `status.input_revision()` per batch and
call `input_for_lease` to discard bytes from a previous turn.

Call `respond_input(request_id, decision)` with `InputDecision::Allow` or
`Decline` as the writer, or `Cancel` as the requester. Only the lender
can reclaim a live loan. Automatic reconnect remains passive.

An older writer can veto either request by typing during the five-second
window. It receives no prompt. If it stays quiet, the request succeeds. With a
daemon older than [ctmux 1.5.35](../../docs/ctmux-protocol.md#input-handoff-in-1535),
`acquire_input` can claim a free pane and borrowing returns
`InputHandoffUnavailable`.

Part of [ctl and ctmux](https://github.com/tokn-ai/ctl). See the
[repository documentation](https://github.com/tokn-ai/ctl#readme) for setup,
platform support, and usage.

Licensed under MIT.
