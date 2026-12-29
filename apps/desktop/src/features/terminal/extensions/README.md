# Desktop activity extensions

An activity extension interprets terminal output for one foreground program.
The desktop client draws the same result in the tab and sidebar. Both local and
SSH sessions use the existing terminal stream.

Desktop bundles trusted TypeScript extensions. A dedicated Web Worker runs each
active program's hooks and shares code across its panes. The UI thread reads
only manifests, collects subscribed signals and draws the result. Terminal
acknowledgements never wait for an extension.

Workers keep expensive code off the UI thread. They still have standard worker
APIs and no hard heap quota. The extension API exposes no terminal input,
filesystem, network or Tauri commands. Desktop does not load third-party
packages or scripts from a session.

## Native and local status

`ctmuxd` tracks [OSC 7501](../../../../../../docs/program-status.md) for each
terminal even when every viewer is closed. With a supporting daemon, the
desktop uses the ordered shell-state snapshots for all programs and skips
raw OSC 7501 worker subscriptions. The Codex worker retains its local OSC
parser for older negotiated contracts.

Call `ctx.reportStatus(report)` to replace the current activation's local
report. The host never transmits these reports back to the daemon. Use
`ctx.clear()` to remove the local indicator without clearing native records.
A crash, detach or program change discards the activation.

| Report | Effect |
| --- | --- |
| `{ state: "working", progress: 65 }` | Show 65% progress. Omit `progress` for running or pass `null` for an indeterminate progress ring. |
| `{ state: "blocked", kind: "permission" }` | Show an approval request. Other reasons are `question` and `auth`. Omitting `kind` shows a general request. |
| `{ state: "idle" }` | Hide this worker's indicator quietly. |
| `{ state: "done" }` or `{ state: "error" }` | Clear this indicator and report completion. Only new live completions create a dot under the `completion` policy. |

Percentages are whole numbers from 0 through 100. An optional `title` and
`message` supply plain single-line display text, bounded to 192 and 2,048
UTF-8 bytes. The worker receives `ctx.nativeState` during a screen sample.
A worker can supply a missing percentage or flag a question over a working
ring. An explicit native percentage or blocking reason takes priority. A
native active report also owns completion alerts, so a screen estimate
cannot signal completion twice. Use `setMetric` for time series such as
htop CPU samples. The existing indicator methods remain supported.

## Add an extension

Create a directory next to `htop` and give the program a unique ID, a display
name and the executable names to match. For example, a tool that prints
`Export 65%` and then `Export complete` could use these three files.

**`exporter/extension.json`**

```json
{
  "id": "exporter",
  "name": "Exporter",
  "match": { "processes": ["export-tool"] },
  "screen": { "region": "cursor", "interval_ms": 200 }
}
```

**`exporter/index.ts`**

```ts
import { defineExtension } from "../api";
import manifest from "./extension.json";

export default defineExtension({
  ...manifest,
  create(ctx) {
    ctx.setUnreadPolicy("completion");
    return {
      onScreenChange(lines) {
        for (let i = lines.length - 1; i >= 0; i--) {
          if (lines[i] === "Export complete") {
            if (ctx.activity?.kind === "progress") ctx.reportStatus({ state: "done" });
            return;
          }
          const match = /^Export (\d{1,3})%$/.exec(lines[i]);
          if (match) {
            ctx.reportStatus({ state: "working", progress: Number(match[1]) });
            return;
          }
        }
      },
    };
  },
});
```

**`exporter/worker.ts`**

```ts
import app from "./index";
import { installWorker } from "../workerRuntime";

installWorker(app);
```

Register the JSON file in [index.ts](./index.ts) with `manifest(exporter)`.
In [workerFactory.ts](./workerFactory.ts), import the worker with
`import ExportWorker from "./exporter/worker?worker&inline"` and add
`["exporter", ExportWorker]` to the map. Vite packages each worker separately.
The UI must never import the hooks directly. For synchronous jsdom tests, add
the extension to [testWorker.ts](./testWorker.ts).
The first matching extension wins. Use lowercase executable names without paths
or Windows `.exe` and `.cmd` suffixes. For scripts, add entry point names to
`match.launchers`. See [Codex](./codex/extension.json) for an example.

## Choose which signals to read

- Prefer explicit program signals. Declare `osc` numbers and implement `onOsc`
  to read Operating System Command messages after xterm assembles split writes.
  Add `"title": true` and implement `onTitleChange` only if the program publishes
  a useful title. In the worker, fold the signals into the provided hints
  object. It starts empty for each write.
- For a shared OSC number, use one rule per code. For example, Cargo declares
  `{ "code": 9, "prefix": "4;", "batch_prefix": "4;1;" }` and Codex declares
  `{ "code": 9, "exclude_prefix": "4;" }`. The host compares literal prefixes
  before counting messages against each extension's limit. All interpretation
  stays inside the worker.
- Use `batch_prefix` only for frequent, non-urgent updates. After a first
  indicator, live updates less than 100 ms apart can wait up to 100 ms for
  more writes while the worker has screen sampling disabled. A completion,
  title change, probe or replay ends the wait. Codex has no batching delay.
- `create(ctx)` runs once per activation. Keep pane state inside it. The active
  extension receives the summary in `onOutput`. Plain writes only trigger
  scheduled screen sampling. To identify a program ahead of process metadata,
  declare one subscribed number as `activation_osc` and implement `matchSignal`.
  Only that OSC code reaches a candidate during a probe. A late `clear` should
  be silent. Call `ctx.release()` when
  signal-based tracking ends. The host calls `onExit` on replacement or detach.
- For a screen fallback choose `header` (up to 48 lines), `cursor` (6), or
  `footer` (12). Reads use the live screen, capped at 512 columns. The host
  coalesces redraws and reads the final frame of a burst without polling.
  Return `"skip"` from `onOutput` to cancel a pending read, or `"now"` to inspect
  the live screen with these hints as soon as the worker replies. Deferred reads receive only the lines.
- Set `screen.changes_only` to `true` if identical samples are interchangeable.
  Immediate reads always reach the worker and become the new comparison
  point, so an identical redraw preserves the result of a title change.
  Switching between replay and live output forces a fresh sample.
  Leave this off for a time series like htop, where repeated values advance
  the graph.
- Each pane has one indicator. Use `setMetric` for a trail of up to 16 percentage
  readings, `setRunning` for a spinner, `setProgress` for a fraction or an unknown
  total, and `setAttention` for a question, approval or other request. Across
  split panes, attention takes priority over progress, running and metrics, in
  that order. Use `clear()` to remove an indicator without reporting completion.
- Choose `output` (default), `silent` or `completion` for unread dots. With
  `completion`, report `done` or `error`, or call `complete()` once per finished
  task. Replayed output never creates a dot. See [Cargo](./cargo/index.ts) for a completion example.
- The host normally falls back to ordinary output alerts when a worker is
  unavailable or a write overflows. Set `unread_on_failure` to `false` when
  an alert would falsely signal completion, as it would for Codex.

## Limits and recovery

- Each worker handles one request at a time for up to 64 panes. Idle workers
  exit after their last pane closes. Extra panes use the fallback policy.
- Screen reads are at least 100 ms apart for ordinary redraws. Each pane queues
  at most 32 writes while awaiting a reply. Consecutive redraws coalesce.
  Signals stay ordered, and replay stays separate from live writes. Queue
  overflow pauses that pane for five seconds. The next write after the pause
  can resume tracking without waiting for the program to exit.
- Up to 16 queued writes for one pane can share a worker request. Hooks still
  see individual writes in order. A screen request or release stops processing
  the batch. The host handles the result before forwarding any remaining writes.
- Titles are capped at 256 code units. OSC payloads longer than 512 code units
  are ignored. Each write holds up to 32 messages per subscribed OSC number.
  An overflowing write resets the affected indicator and uses the fallback policy.
- The first request has a two-second deadline, including worker startup.
  Later requests have 500 ms. A timeout or worker crash clears that extension's
  state. New output can start a replacement. A second failure within one minute
  pauses that extension for five seconds. Recovery waits for new output
  without a polling timer.

Keep hooks synchronous and read-only. Avoid retaining terminal content or
performing I/O. Test matching, ambiguous output, replay and cleanup with the
[per-pane tests](../paneActivity.test.ts). From the repository root, run
`pnpm desktop:check` and `pnpm desktop:test src/features/terminal`.

Run `node apps/desktop/scripts/benchmark-activity.mts` for a synthetic minute
of redraws, status updates, bursts and ordinary shell output. The script
explains how to compare revisions. Check the per-pane digests and unread counts
alongside CPU time, worker requests and estimated bytes. The measurements
exclude rendering and network traffic.
