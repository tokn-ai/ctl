import type { Terminal } from "@xterm/xterm";
import { oscProgress } from "./appSignals";
import { codexProgramStatus, type CodexDialogStatus, type CodexProgramStatus } from "./codexActivity";

export interface ActivityHints {
  codex?: CodexProgramStatus;
  dialogs?: Map<string, CodexDialogStatus["status"]>;
  started?: boolean;
  completed?: boolean;
  progress?: Exclude<ReturnType<typeof oscProgress>, null>;
  title?: string;
  notification?: boolean;
}

export interface ActivitySource {
  takeHints(): ActivityHints | undefined;
  lines(region: "header" | "cursor" | "footer"): string[];
}

/** Let xterm handle split escape sequences. Don't keep output, scrollback or
 * notifications from the offscreen adapter used to reconstruct history. */
export class ActivityReader implements ActivitySource {
  private hints?: ActivityHints;
  recording = false;

  constructor(private readonly terminal: Terminal) {
    terminal.parser.registerOscHandler(7501, (data) => {
      if (this.recording) {
        const status = codexProgramStatus(data);
        if (status) {
          const hints = this.hints ??= {};
          if (typeof status === "object") {
            // Keep only the final event for each known startup dialog.
            (hints.dialogs ??= new Map()).set(status.id, status.status);
            return false;
          }
          // A result and its following idle status can arrive in one write.
          if (status === "done" || status === "error") hints.completed = true;
          if (status === "working") {
            hints.started = true;
            hints.completed = false;
          }
          hints.codex = status;
        }
      }
      return false;
    });
    terminal.parser.registerOscHandler(9, (data) => {
      if (this.recording) {
        const progress = oscProgress(data);
        if (progress !== null) (this.hints ??= {}).progress = progress;
        else if (data && !data.startsWith("4;")) (this.hints ??= {}).notification = true;
      }
      return false;
    });
    terminal.onTitleChange((title) => {
      if (this.recording) (this.hints ??= {}).title = title.slice(0, 256);
    });
  }

  takeHints() {
    const hints = this.hints;
    this.hints = undefined;
    return hints;
  }

  lines(region: "header" | "cursor" | "footer") {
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
