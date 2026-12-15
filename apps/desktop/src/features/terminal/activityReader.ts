import type { Terminal } from "@xterm/xterm";
import { extensions } from "./extensions";
import type { ActivityManifest, ScreenRegion } from "./extensions/api";
import type { Signals } from "./extensions/messages";

interface ActivityHints extends Signals {
  overflow?: Set<number>;
}

export interface ActivitySource {
  takeHints(): ActivityHints | undefined;
  lines(region: ScreenRegion): string[];
}

/** xterm assembles split sequences. Only collect bounded data here, never
 * execute a parser supplied by an extension on the rendering thread. */
export class ActivityReader implements ActivitySource {
  private hints?: ActivityHints;
  private readonly counts = new Map<number, number>();
  recording = false;

  constructor(private readonly terminal: Terminal, registered: readonly ActivityManifest[] = extensions) {
    const codes = new Set(registered.flatMap((app) => app.osc ?? []));
    for (const code of codes) {
      terminal.parser.registerOscHandler(code, (payload) => {
        if (this.recording && payload.length <= 512) {
          const frame = this.hints ??= {};
          const count = this.counts.get(code) ?? 0;
          if (count < 32) {
            this.counts.set(code, count + 1);
            (frame.osc ??= []).push([code, payload]);
          } else {
            (frame.overflow ??= new Set()).add(code);
          }
        }
        return false;
      });
    }
    if (registered.some((app) => app.title)) terminal.onTitleChange((title) => {
      if (this.recording) (this.hints ??= {}).title = title.slice(0, 256);
    });
  }

  takeHints() {
    const hints = this.hints;
    this.hints = undefined;
    if (hints?.osc) this.counts.clear();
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
      lines.push(buffer.getLine(buffer.baseY + row)?.translateToString(true, 0, Math.min(512, this.terminal.cols)).slice(0, 512) ?? "");
    }
    return lines;
  }
}
