# Desktop activity extensions

An activity extension interprets terminal output for one foreground program.
The desktop client draws the same result in the tab and sidebar. Both local and
SSH sessions use the existing terminal stream.

These are trusted TypeScript modules compiled into Desktop. They run in the
app's JavaScript environment without a sandbox. Desktop does not load packages
from a user directory or from a remote host.

## Add an extension

Create a directory next to `htop` and give the program a unique ID, a display
name and the executable names to match. For example, a tool that prints
`Export 65%` and then `Export complete` could use these two files.

**`exporter/extension.json`**

```json
{
  "id": "exporter",
  "name": "Exporter",
  "match": { "processes": ["export-tool"] }
}
```

**`exporter/index.ts`**

```ts
import { defineExtension } from "../api";
import manifest from "./extension.json";

export default defineExtension({
  ...manifest,
  screen: { region: "cursor", interval_ms: 200 },
  create(ctx) {
    ctx.setUnreadPolicy("completion");
    return {
      onScreenChange(lines) {
        for (let i = lines.length - 1; i >= 0; i--) {
          if (lines[i] === "Export complete") {
            if (ctx.activity?.kind === "progress") ctx.complete();
            return;
          }
          const match = /^Export (\d{1,3})%$/.exec(lines[i]);
          if (match) {
            ctx.setProgress(Number(match[1]) / 100);
            return;
          }
        }
      },
    };
  },
});
```

Import the default export in [index.ts](./index.ts) and add it to `extensions`.
The first matching extension wins. Use lowercase executable names without paths
or Windows `.exe` and `.cmd` suffixes. For scripts, add entry point names to
`match.launchers`. See [Codex](./codex/extension.json) for an example.

## Choose which signals to read

- Prefer explicit program signals. Declare `osc` numbers and implement `onOsc`
  to read Operating System Command messages after xterm assembles split writes.
  Implement `onTitleChange` only if the program publishes a useful title.
  Those parsers run before foreground matching. Keep only a small summary in
  the provided hints object, which starts empty for each extension and write.
- `create(ctx)` runs once per activation. Keep pane state inside it. The active
  extension receives the summary in `onOutput`, or `undefined` for a plain write.
  Use `matchSignal` only for messages that identify their sender before process
  metadata arrives. A late `clear` should be silent. Call `ctx.release()` when
  signal-based tracking ends. The host calls `onExit` on replacement or detach.
- For a screen fallback choose `header` (up to 48 lines), `cursor` (6), or
  `footer` (12). Reads use the live screen, capped at 512 columns. The host
  coalesces redraws and reads the final frame of a burst without polling.
  Return `"skip"` from `onOutput` to cancel a pending read, or `"now"` to inspect
  this frame and its hints immediately. Deferred reads receive only the lines.
- Each pane has one indicator. Use `setMetric` for a trail of up to 16 percentage
  readings, `setRunning` for a spinner, `setProgress` for a fraction or an unknown
  total, and `setAttention` for a question, approval or other request. Across
  split panes, attention takes priority over progress, running and metrics, in
  that order. Use `clear()` to remove an indicator without reporting completion.
- Choose `output` (default), `silent` or `completion` for unread dots. With
  `completion`, call `complete()` once per finished task. Replayed output never
  creates a dot. See [Cargo](./cargo/index.ts) for a completion example.

Keep hooks synchronous and read-only. Avoid retaining terminal content or
performing I/O. Test matching, ambiguous output, replay and cleanup with the
[per-pane tests](../paneActivity.test.ts). From the repository root, run
`pnpm desktop:check` and `pnpm desktop:test src/features/terminal`.
