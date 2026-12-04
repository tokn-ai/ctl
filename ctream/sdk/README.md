# ctream TypeScript SDK

`@tokn-ai/ctream-sdk` lets a Node.js or Bun agent observe and control a selected
display or window on the local machine or over SSH. A screenshot contains the
PNG and its dimensions. Pointer actions accept screenshot coordinates or
relative movement from the current pointer. The SDK also exposes keyboard shortcuts, OCR, and Wayland
accessibility controls. A live watch reports who is connected to that source
and which actions they take.

For a browser viewer or browser-based agent, use the `@tokn-ai/ctream-sdk/browser`
entry point and a WebRTC gateway on the display host. It supports LAN/VPN HTTP
signaling, live video, native-resolution PNGs, and daemon-arbitrated control.
[Browser setup and SDK example](../browser/README.md)

## Install from this checkout

Build the CLI on the machine running your TypeScript application and pack the
SDK from the repository root.

```sh
cargo install --locked --path ctream/cli
pnpm install --frozen-lockfile
pnpm --dir ctream/sdk pack
```

In the downstream project, install the resulting tarball. Adjust the relative
path to your checkout.

```sh
pnpm add ../ctl/ctream/sdk/tokn-ai-ctream-sdk-0.1.8.tgz
```

Install `ctream-agent` on the display host with
`cargo install --locked --path ctream/agent` or use the agent from an existing
ctream installation. For remote access, use the SSH destination and agent
executable that work with `ctream --host HOST list --json`. On macOS, run
`ctream-agent serve` in the logged-in desktop session with Screen Recording
permission for capture and Accessibility permission for input.
[Platform setup](https://github.com/tokn-ai/ctl/blob/main/docs/proposals/0020-ctream.md#macos-over-ssh)

## Observe and act

```ts
import { Ctream, findText } from "@tokn-ai/ctream-sdk";

const ctream = new Ctream({ host: process.env.CTREAM_HOST });
const displays = await ctream.displays();
console.log(displays.map(({ target, selectable }) => ({ target, selectable })));

// Select the display and exact title supplied by the caller.
const [target, title] = process.argv.slice(2);
if (!target || !title) throw new Error("supply a display target and a window title");
const window = await ctream.resolveWindow(target, { title });
try {
  const capabilities = await window.capabilities();
  const frame = await window.screenshot({ source: "original" });

  if (capabilities.input) {
    const matches = await findText(frame, "Continue");
    if (matches.length !== 1) throw new Error("expected one visible Continue label");
    await window.click(matches[0], { size: [frame.width, frame.height] });
    const after = await window.screenshot();
    const png = Buffer.from(after.data, "base64");
    console.log(after.width, after.height, png.length);
  }
} finally {
  await window.close();
}
```

`findText` is optional. It runs Tesseract on the **caller’s machine** and uses
its installed language data (`eng` by default). It matches whole words or a
phrase on one line and returns the text, bounding box and center in screenshot
pixels. For example, `findText(frame, label, { language: "deu" })` selects the
German model. A vision agent can consume `frame.data` directly and call
`window.click({ x, y })` using a point from its observation.

### Selecting a target

- `new Ctream()` uses the local host. `new Ctream({ host })` uses SSH. The
  constructor accepts `executable` for the local CLI, `agent` for the display
  host’s executable, and `ssh_program` and `ssh_args` for an SSH-compatible
  launcher. An optional `timeout_ms` bounds a
  discovery command or dispatched session request.
- `displays()` includes each display’s metadata and its selectable target,
  such as `:0`, `wayland-0`, `windows-1`, or `macos`. An inaccessible
  display has a null target. `windows(target)` returns `id`, `app_id`, and
  `title`. On Windows, `windows("windows")` lists windows across monitors.
- `session(target)` selects a display. `session(target, window.id)` selects a
  specific window. `resolveWindow(target, { app_id, title })` accepts either
  field or both and requires exactly one match. Discover the window again
  if the application recreates it.

### Screenshot sources

`await session.screenshot()` returns a PNG from the live capture. For fine
text, OCR, or pixel comparisons, request a fresh capture at the selected
display's or window's native dimensions. This works inside `withTurn` too.

```ts
const image = await session.screenshot({ source: "original" });
const png = Buffer.from(image.data, "base64");
```

Both sources return `width`, `height`, `mime_type` and base64 `data`.
Absolute pointer input uses the most recent successful screenshot's dimensions.
When acting on an earlier image, pass its `[width, height]` explicitly.
`screenshot({ source: "stream" })` selects the default again for that call.

Original captures support up to 16,384 pixels per side and 33,554,432 pixels
in total. A larger native image returns an error.
Wayland window capture uses the compositor's full-resolution buffer. When a
window stays idle, the compositor can keep the same buffer until its next repaint.
For a Wayland display spanning multiple outputs, the image dimensions refer
to grim's combined desktop canvas.

Original capture requires display-host `ctream_agent` 1.1.20. Update the
running desktop daemon on Linux and Windows, or the GUI worker on macOS.
Windows originals use Windows Graphics Capture in the interactive desktop session.
A capture failure or an older host returns an error. The same session can
continue using streamed screenshots.

### Session lifetime

Keep the object returned by `session()` or `resolveWindow()` for the whole
task. Its first operation starts one local `ctream session` process. The first
streamed screenshot opens a capture stream, which keeps receiving complete frames until
the session closes. On updated agents, the first physical input opens a second
channel to the same target. Subsequent pointer and keyboard calls reuse it.
Accessibility operations still issue individual agent requests.

Calls on one session run in submission order. Call `await session.close()`
in a `finally` block to release its channels and wait for the CLI to exit.
Set `timeout_ms` to bound how long a pending request can delay close.
Runtimes with async disposal also support `await using session = ctream.session(target)`.
The SDK never replays input after a disconnect or timeout. If the connection
fails, open a new session and observe the application before deciding what to do.

The default SDK configuration requires a local CLI with `ctream_sdk` 1.0.4
and a display host with `ctream_agent` 1.1.16. On Wayland, update
`ctream-wayland-input` alongside the agent. On macOS, also update the
running `ctream-agent serve` GUI worker.

### Agents on different machines

Construct one client per agent. When you omit `agent_id`, the SDK picks a
lowercase word and four random hexadecimal characters, such as `otter#7c2a`.
Read `client.agent_id` to correlate its actions with the host's history. The
client uses that ID for every session it opens. Pass an explicit ID to keep
the same label across application restarts.

```ts
import { Ctream } from "@tokn-ai/ctream-sdk";

const client = new Ctream({ host: "display-host" });
console.log(client.agent_id);
await using window = await client.resolveWindow(":0", { title: "Editor" });
await window.pressKeys("Tab");
```

On the **display host**, use the desktop account that runs ctream to read its
recent activity. The command returns JSON, newest first.

```sh
ctream-agent activity --limit 20
```

Each entry contains the caller's `agent_id`, a host-generated `session_id` and
`action_id`, a timestamp in Unix milliseconds, the selected target and window,
the operation name, and its status. A host records `unknown` before dispatch.
It updates the entry to `succeeded` on acknowledgement or `failed` on a
reported error. An interrupted operation can leave an unknown entry, and a
failed batch can have partial effects. History retains the newest 10,000
mutations. Typed text, keys, coordinates, and screenshots stay out of history.

The display host starts `ctream-agent daemon` when the first client needs it.
An online host upgrade keeps the same SDK session, watch iterator and participant
identity. Screenshots can briefly show the last frame. An open `withTurn()`
keeps its original deadline, and dispatched input keeps its original audit ID.
When both daemon builds support startup rollback, a failed candidate is
retried once. If it fails again, the previous daemon resumes the same SDK
session and watch iterator. A pending click completes through that session.
The host operator runs `ctream-agent daemon upgrade` from the desired agent
installation. The running daemon, successor and host-side session relays must
support handoff. For a legacy installation, activate the update after the
existing sessions have finished.

The daemon admits and dispatches each input request and owns its audit record.
With `turns: true`, a successful mutation returns an `ActionReceipt` whose
`action_id` also appears on its overlay event when one is emitted. A journaled
turn conflict throws `CtreamTurnError` with an `action_id`; a reported driver failure
throws `CtreamActionError` with that ID. Older session protocols return
`undefined` on success. Use `ctream-agent activity --details` on the host to
look up the ID. A refused input row has status `failed`, a `refusal_code`, and
the `owner_id` when another participant holds the desktop.

Agents connecting to the same display-host account can keep independent
sessions open on the same window. The host serializes whole pointer, keyboard,
and accessibility actions across SDK sessions. Observations run independently,
so another agent can change the screen between a screenshot and the next
action. When two clients happen to use the same label, the host-generated
session IDs distinguish their sessions.

`agent_id` is a caller-supplied or generated label. SSH authenticates the
connecting account. Explicit labels such as `reviewer` can contain 1–64
ASCII letters, digits, periods, underscores, and hyphens and must start with
a letter or digit. These labels also work with local CLI contract 1.0.3 and
host contract 1.1.15. An explicit ID in the generated format uses the newer
contracts and has the same 64-character limit. A host that cannot attribute
the session rejects it before dispatch.

### Taking a control turn

Construct a client with `turns: true` to reserve desktop input across a
sequence of actions. The reservation covers the display-host account's
desktop, including sessions on its other displays and windows. Reads such
as screenshots and accessibility queries remain available to other agents.

```ts
import { Ctream, CtreamTurnError } from "@tokn-ai/ctream-sdk";

const client = new Ctream({ host: "display-host", turns: true });
await using editor = await client.resolveWindow(":0", { title: "Editor" });
try {
  const frame = await editor.withTurn(async turn => {
    await turn.pressKeys("ctrl+a");
    await turn.typeText("Draft");
    return turn.screenshot();
  }, { ttl_ms: 5_000 });
  console.log(frame.width, frame.height);
} catch (error) {
  if (!(error instanceof CtreamTurnError)) throw error;
  if (error.code === "busy") console.log("Input is held by", error.owner_id);
  if (error.code === "stale_turn") console.log("The turn ended before completion");
  if (error.code === "input_stopped") console.log("The display host has paused agent input");
}
```

`withTurn` acquires before running the callback, returns its result, and
releases the turn when it settles or throws. Use the callback's `turn`
handle for every mutation in that sequence. Its methods mirror the session's
read and input methods and share the most recent screenshot dimensions.
Calls made directly on `editor` are independent. A retained callback handle
rejects further use with `stale_turn` after the callback completes.
Await `withTurn()` before closing the session to let the callback finish.

The default reservation lasts 10,000 ms. Supply an integer `ttl_ms` from
1 through 30,000. The host ends the reservation on release, expiry, or
disconnect. Actions already dispatched can have taken effect. A competing
acquisition returns `busy` immediately. When the host supplies `owner_id`,
it is the holder's participant ID. On `stale_turn`, observe the current
screen before deciding which actions still apply.

Turn-enabled sessions and watches require local `ctream_sdk` 1.0.7 (build 7)
and host `ctream_agent` 1.1.19 (build 19). The client surfaces a failed
negotiation before the callback runs.

### Watching participants and actions

`client.watch(target, window_id?)` follows one exact display or window on the
display host. The first read joins as an observer with the client's `agent_id`.
Each independent SDK watch and control session has its own host-issued participant ID,
even when they share an agent label. Key the roster by `participant_id`.

```ts
import { Ctream } from "@tokn-ai/ctream-sdk";

const client = new Ctream({ host: "display-host" });
const roster = new Map<string, string>();
for await (const event of client.watch(":0", "x11-7")) {
  switch (event.type) {
    case "snapshot":
      for (const p of event.participants) roster.set(p.participant_id, p.agent_id);
      console.log("Watching as", event.self_id);
      break;
    case "joined":
      roster.set(event.participant.participant_id, event.participant.agent_id);
      break;
    case "left":
      roster.delete(event.participant_id);
      break;
    case "action":
      console.log(roster.get(event.participant_id), event.action);
      break;
  }
}
```

The initial snapshot includes the observer. Subsequent events report joins,
leaves, and live actions. Absolute pointer events contain normalized `[x, y]`
coordinates in `[0, 1]`, measured from the top left of the selected source.
A drag carries `from` and `to`. Keyboard, text, and accessibility actions
carry only the operation name. Use `client.session()` to dispatch input.

Use `client.watch(target, window_id, { protocol: "1.0.9" })` with an updated
CLI and display host to receive relative pointer actions. They carry signed
`dx` and `dy` in host pointer units. The initial snapshot is followed by the
current desktop turn. Earlier watch versions continue receiving their existing
events. A completed key hold appears as `press_keys` on all watch versions.
Select `protocol: "1.0.10"` to also receive confirmed `button_down` and
`button_up` actions with the button name. Moves during a hold appear as
`move_relative`. A forced release during takeover, expiry, or disconnect
can end a hold without a final `button_up` event.

Leaving the loop with `break` closes the watch and waits for the CLI to exit.
You can also call `await watch.close()` from another task to interrupt a
pending read, or use `await using watch = client.watch(target)`. A watch
supports one pending read at a time and may stay quiet indefinitely. A
disconnect can end iteration or raise an error. Open a new watch to get a
fresh roster. Events during the gap are unavailable. A stalled consumer can
be disconnected by the host. On Bun, the SDK also disconnects when pending
output exceeds 1 MiB.

Watching requires a local CLI supporting `ctream_sdk` 1.0.5 (build 5)
and a display host supporting `ctream_agent` 1.1.17 (build 17).

With `turns: true`, the snapshot is immediately followed by a `turn` event.
Its `holder` is a participant and `expires_at_ms` is the host's Unix epoch
time in milliseconds. Both are null when no explicit turn is reserved. A gesture
already admitted by the host can still be finishing. Later `turn` events
track changes across the desktop, so the holder can be outside the selected
source's roster. An `action` event can include the host's `action_id` UUID
for lookup in `ctream-agent activity --details --limit 20`. The detailed
rows include the host account's `account_id` and a public `turn_ref` that
groups the actions admitted under one turn. The private `turn_id` stays
with the issuing connection.

### Actions and observation

| Task | TypeScript call |
| --- | --- |
| Read a screenshot from the stream | `await session.screenshot()` |
| Move, click or drag | `move(point)`, `click(point, { button: "right" })`, `drag(from, to)` |
| Move from the current pointer position | `moveRelative(20, -5)` |
| Move and observe while a button stays pressed | `withMouseButton("left", async mouse => { … })` |
| Scroll at a point | `scroll(point, "down", { steps: 3 })` |
| Enter text or press a shortcut | `typeText("Hello!")`, `pressKeys("ctrl+a")`, `pressKeys(["Super_L", "Return"])` |
| Hold physical keys for a duration | `holdKeys(["Shift_L", "w"], 300)` |
| Inspect a window’s controls | `const controls = await session.elements()` |
| Invoke an advertised action | `invoke(control.path, index, control.actions[index])` |
| Replace an editable control’s contents | `setText(control.path, text)` |

Absolute pointer coordinates are integers from the top-left pixel of the selected
image. By default the session uses the dimensions of its most recent
screenshot. Supply the source dimensions explicitly for an earlier frame or
after processing an image asynchronously. Map points from a resized model
image back to the source image first. Scrolling accepts 1–256 steps.

`moveRelative(dx, dy)` uses signed 32-bit integer deltas. The host measures
them in pixels on X11 and Windows, logical points on macOS, and compositor
coordinates on Wayland. Positive values move right and down. The selected
source and the native driver bound the motion. It works before the first
screenshot. `holdKeys(keys, durationMs)` holds one physical key or a chord
for 1–30,000 milliseconds on the display host, then releases it. Both work on
the session and inside `withTurn`. Allow enough time in the turn and request
timeout for the desired hold. These operations require `ctream_sdk` 1.0.9
and display-host `ctream_agent` 1.1.21.

Use `withMouseButton(button, callback)` when the next move depends on what the
agent sees during a drag. Position the pointer first if the gesture must start
at a particular pixel. The host presses at the current pointer within the
selected target and keeps the
same input worker through release.

```ts
await session.move({ x: 120, y: 80 }, [800, 600]);
const frame = await session.withMouseButton("left", async mouse => {
  await mouse.moveRelative(32, -8);
  const frame = await mouse.screenshot({ source: "original" });
  await mouse.moveRelative(-4, 0);
  return frame;
});
```

The callback starts after the press is acknowledged. Its handle supports
relative motion and screenshots. On success the promise returns the callback
value after release. A thrown callback also releases the button. Other agents
can still observe while the host reserves input for the gesture. The host
releases held input on disconnect, emergency stop, or after 30 seconds.
Inside `turn.withMouseButton(...)`, the turn’s earlier expiry also ends the
hold. A late move or release receives `stale_turn`. Takeover can return
`input_stopped`. Create a new scope if further input is appropriate.
This API requires `@tokn-ai/ctream-sdk` 0.1.7, host `ctream_agent` 1.1.22,
and host-local `ctream_daemon` 1.0.5.

The TypeScript SDK sends one request at a time. A direct CLI client should
keep stdin open and read the reply to a timed hold before sending more input.
If stdin closes or queued input fills the host's read buffer during a hold,
the host closes that control lane and releases the keys.

From a terminal on the display host, run `ctream-agent daemon stop-input`
to take over. The command waits for ctream to release held input. Connected
agents can still observe the display. The host rejects new input and reports
`input_stopped` to turn-aware sessions. Run `ctream-agent daemon resume-input` on the host to
allow input again. Agents can use their existing sessions and acquire fresh turns.
Stop and resume use the host user's daemon management endpoint. A shell
running as that OS user can issue either command.

`pressKeys` sends a simultaneous chord of up to 32 physical keys, then releases
them in reverse order. `typeText` sends US keyboard positions for printable
ASCII, tabs, and line breaks. The active keyboard layout and Caps Lock affect
the resulting text. Wayland editable controls accept Unicode via `setText`.
Physical input resolves when the agent acknowledges dispatch. Applications
can repaint later. A screenshot returns a complete frame from the selected
stream and includes its current dimensions after a resize. Later screenshots
wait up to 250 ms for an update and can return the same frame on an idle
desktop. To verify an action, check for the expected visual or accessibility
state and observe again within your application's deadline.

| Selected target | Screenshot | Pointer and keyboard | Accessibility elements and actions |
| --- | --- | --- | --- |
| X11 display or window | Yes | Yes | — |
| Wayland display | Yes | Yes | — |
| Wayland window | Yes | — | Yes, with AT-SPI |
| Windows monitor or window | Yes | Yes | — |
| macOS window | Yes | Yes, with a matching active capture | — |

`capabilities()` describes operations supported for that type of target. The
display host checks permissions, backend availability, and window identity
when each operation runs. The SDK holds the required capture during macOS
window input. Each named macOS session binds input to its own live window
capture. CLI sessions pinned to 1.0.2 and the viewer share the legacy capture slot.

## Moving an AUV workflow

| AUV workflow | ctream equivalent |
| --- | --- |
| Connect and select a Runner or Device | Construct `Ctream` with the local or SSH connection |
| `runner.displays.list()`, `runner.windows.resolve(...)` | `ctream.displays()`, `ctream.resolveWindow(target, { app_id, title })` |
| Capture a frame and fetch its encoded image | `session.screenshot()` returns dimensions, MIME type, and base64 PNG in one call |
| Find a label and click its center | `findText(frame, label)`, then `session.click(match)` on a target with input |
| Click, scroll, type, or send a chord to a window | Use the corresponding method on the selected session |

AUV window coordinates can be logical points. Recompute positions using the
ctream screenshot’s pixel dimensions when migrating a recorded workflow.
Run tracing, Device pairing, extension runners, clipboard paste, and browser
transports have no direct ctream SDK equivalent.
[AUV TypeScript Runner API](https://github.com/moeru-ai/auv/blob/main/js/packages/sdk/README.md#call-runner-capabilities)

## CLI operation reference

`ctream watch TARGET [--window ID] [--agent-id ID] --protocol 1.0.5`
streams the live events above as UTF-8 JSON, one record of up to 64 KiB
excluding the newline. Keep stdin open while observing. Close it to leave.

Use `--protocol 1.0.7` (build 7) to receive desktop turns and daemon-confirmed input events. Build 6 retains turn events and accepts client-reported overlay hints.
The same version on `session` adds `{"operation":"acquire_turn","ttl_ms":5000}`.
A grant returns a result containing an opaque `turn_id`. Send it as a
top-level field on every mutation within that turn and finish with
`{"operation":"release_turn","turn_id":"…"}`. A successful release returns
null. Busy and stale requests use the error envelope with a machine-readable
`code` of `busy` or `stale_turn` and an optional `owner_id`.
While the host has stopped input, a refused request carries `code: "input_stopped"`.

On a named or turn-enabled session, send
`{"operation":"original_screenshot","protocol":"1.0.8"}` for one native PNG.
The request selects SDK build 8 for this read only. It uses the existing
relay and returns the same screenshot result as `{"operation":"screenshot"}`.

Other languages can open `ctream session TARGET [--window ID] [--agent-id ID]`.
The default contract, `ctream_sdk` 1.0.4 (build 4), generates an ID when the
option is omitted and uses it for the life of that process. Read the ID in the
host's activity history, or pass a known ID to correlate it with caller logs.
SDK 1.0.3 (build 3) requires an explicit classic label. Both use the same
newline-delimited requests and replies as 1.0.2.

To open a legacy session outside host attribution and action ordering, pass
`--protocol 1.0.2` (build 2) and omit `--agent-id`.
Write one UTF-8 JSON operation per line, up to 64 KiB excluding the newline.
Read one flushed JSON reply per request, in order. Success carries
`{"ok":true,"result":...}`. An operation error carries
`{"ok":false,"error":"..."}` and allows the next request. Closing stdin
releases the session. A truncated or oversized record ends the process with
a nonzero exit status.

```sh
printf '%s\n' '{"operation":"capabilities"}' '{"operation":"screenshot"}' |
  ctream session :0 --protocol 1.0.4
```

The retained one-shot contract, version 1.0.1
(build 1) reads one UTF-8 JSON object of up to 64 KiB on stdin. A successful
process writes one JSON value and a newline to stdout. A failure exits with
a nonzero status and writes a diagnostic to stderr.

```sh
printf '%s\n' '{"operation":"capabilities"}' | ctream do :0 --protocol 1.0.1
printf '%s\n' '{"operation":"screenshot"}' | ctream do :0 --window x11-7 --protocol 1.0.1
```

| `operation` | Additional request fields | Result |
| --- | --- | --- |
| `capabilities` | — | `{capture,input,semantics}` booleans |
| `screenshot` | — | `{width,height,mime_type,data}` |
| `original_screenshot` | `protocol: "1.0.8"` on a host-attributed session | `{width,height,mime_type,data}` |
| `move` | `point,size` | `null` |
| `move_relative` | `protocol: "1.0.9", dx, dy` on a host-attributed session | `null` |
| `button_down` / `button_up` | `protocol: "1.0.10", gesture_id, button` on a host-attributed session | `null` with an action receipt |
| `button_move_relative` | `protocol: "1.0.10", gesture_id, dx, dy` on the same session | `null` with an action receipt |
| `click` | `point,size,button` | `null` |
| `drag` | `from,to,size,button` | `null` |
| `scroll` | `point,size,direction,steps` | `null` |
| `press_keys` | `keys` array of native ctream key names | `null` |
| `hold_keys` | `protocol: "1.0.9", keys, duration_ms` on a host-attributed session | `null` |
| `type_text` | `text` | `null` |
| `elements` | — | Array of window controls |
| `invoke` | `path,index,name` | `null` |
| `set_text` | `path,text` | `null` |

Each button scope uses a fresh UUID for `gesture_id`. Use the same UUID for
its press, moves and release. A turn-bound scope also sends its `turn_id`
with each input request.

A point is `{"x":10,"y":15}`, a size is `[width,height]`, a button is
`left`, `middle`, or `right`, and a direction is `up`, `down`, `left`, or
`right`. Use `ctream list --json` and `ctream windows TARGET --json` for
discovery. The CLI chooses the retained remote agent contract for each operation.
