import type { Terminal } from "@xterm/xterm";
import { extensions } from "./extensions";
import type { ActivityExtension, ScreenRegion } from "./extensions/api";

export type ActivityHints = Map<ActivityExtension, object>;

export interface ActivitySource {
  takeHints(): ActivityHints | undefined;
  lines(region: ScreenRegion): string[];
}

/** Let xterm assemble split sequences. Each subscriber folds its own signals
 * into a per-write summary, never a queue of terminal output or scrollback. */
export class ActivityReader implements ActivitySource {
  private hints?: ActivityHints;
  recording = false;

  constructor(private readonly terminal: Terminal, registered: readonly ActivityExtension[] = extensions) {
    const codes = new Set(registered.flatMap((app) => app.osc ?? []));
    for (const code of codes) {
      const subscribers = registered.filter((app) => app.osc?.includes(code) && app.onOsc);
      terminal.parser.registerOscHandler(code, (payload) => {
        if (this.recording) for (const app of subscribers) {
          this.record(app, (hints) => app.onOsc?.(hints, code, payload));
        }
        return false;
      });
    }
    const titles = registered.filter((app) => app.onTitleChange);
    if (titles.length) terminal.onTitleChange((title) => {
      if (this.recording) for (const app of titles) {
        this.record(app, (hints) => app.onTitleChange?.(hints, title.slice(0, 256)));
      }
    });
  }

  private record(app: ActivityExtension, fold: (hints: object) => void) {
    const frame = this.hints ??= new Map();
    const hints = frame.get(app) ?? {};
    try {
      fold(hints);
      frame.set(app, hints);
    } catch {
      // A faulty parser must not interrupt xterm or other subscribers.
      frame.delete(app);
    }
  }

  takeHints() {
    const hints = this.hints;
    this.hints = undefined;
    return hints;
  }

  lines(region: ScreenRegion) {
    const buffer = this.terminal.buffer.active;
    const rows = this.terminal.rows;
    // Read the live screen even when the user has scrolled into history.
    const end = region === "header" ? Math.min(rows, 48) :
      region === "cursor" ? Math.min(rows, buffer.cursorY + 1) : Math.min(rows, buffer.cursorY + 4);
    const start = region === "header" ? 0 : Math.max(0, end - (region === "cursor" ? 6 : 12));
    const lines: string[] = [];
    for (let row = start; row < end; row++) {
      lines.push(buffer.getLine(buffer.baseY + row)?.translateToString(true, 0, Math.min(512, this.terminal.cols)) ?? "");
    }
    return lines;
  }
}
