import type { IBuffer, IDisposable, IMarker, Terminal } from "@xterm/xterm";

export interface LatestOutputStatus {
  readonly above_latest: boolean;
  readonly new_output: boolean;
}

export const AT_LATEST_OUTPUT: LatestOutputStatus = { above_latest: false, new_output: false };
const REVIEWING_OUTPUT: LatestOutputStatus = { above_latest: true, new_output: false };
const UNREAD_OUTPUT: LatestOutputStatus = { above_latest: true, new_output: true };

interface WriteSnapshot {
  buffer: IBuffer;
  anchor: IMarker | undefined;
  base: number;
  rows: string[];
}

function lineText(buffer: IBuffer, line: number): string {
  return buffer.getLine(line)?.translateToString(true) ?? "";
}

function hasText(buffer: IBuffer, start: number, end: number): boolean {
  for (let row = end - 1; row >= start; row--) {
    if (lineText(buffer, row).trim()) return true;
  }
  return false;
}

/** Viewport state for one cached pane, independent of its current xterm adapter. */
export class LatestOutput {
  private terminal: Terminal | null = null;
  private scroll_listener: IDisposable | null = null;
  private status = AT_LATEST_OUTPUT;
  private review_distance = 0;
  private has_text = false;
  private restoring = 0;
  private reviewing_write = false;
  private page_top?: number;

  constructor(private readonly onChange: () => void) {}

  getStatus(): LatestOutputStatus { return this.status; }
  getReviewDistance(): number { return this.review_distance; }

  /** Saved pages use negative rows relative to the first live buffer row. */
  reviewPage(top?: number): void {
    this.page_top = top;
    this.updatePosition();
  }

  attach(terminal: Terminal): void {
    if (terminal === this.terminal) return;
    this.scroll_listener?.dispose();
    this.terminal = terminal;
    this.reviewing_write = false;
    this.has_text = false;
    this.scroll_listener = terminal.onScroll(() => {
      // xterm scrolls before the write callback can classify new text. Let
      // afterWrite publish the final distance or unread state in one step.
      if (!this.reviewing_write) this.updatePosition();
    });
    this.updatePosition();
  }

  detach(terminal: Terminal): void {
    if (terminal !== this.terminal) return;
    this.scroll_listener?.dispose();
    this.scroll_listener = null;
    this.terminal = null;
    this.reviewing_write = false;
    this.updatePosition();
  }

  async restore(operation: () => Promise<void>): Promise<void> {
    this.restoring += 1;
    try {
      await operation();
    } finally {
      this.restoring -= 1;
      this.has_text = false;
      this.updatePosition();
    }
  }

  beforeLiveWrite(terminal: Terminal, visible: () => boolean): WriteSnapshot | undefined {
    if (terminal !== this.terminal || this.restoring || this.status.new_output) return;
    const buffer = terminal.buffer.active;
    if (buffer.type !== "normal" || (this.page_top === undefined && buffer.viewportY >= buffer.baseY) || !visible()) return;
    const base = buffer.baseY;
    this.reviewing_write = true;
    return {
      buffer,
      // Mark the last immutable scrollback line so its movement accounts for
      // trimming at the scrollback limit without tracking every written row.
      anchor: terminal.registerMarker(-buffer.cursorY - 1),
      base,
      rows: Array.from({ length: terminal.rows }, (_, row) => lineText(buffer, base + row)),
    };
  }

  afterWrite(terminal: Terminal, snapshot: WriteSnapshot | undefined, visible: boolean): void {
    try {
      if (terminal !== this.terminal) return;
      if (snapshot) this.reviewing_write = false;
      if (this.restoring) return;
      const buffer = terminal.buffer.active;
      if (buffer.type !== "normal") {
        this.updatePosition();
        return;
      }
      if (!this.has_text) this.has_text = hasText(buffer, buffer.baseY, buffer.length);
      if (!snapshot || !visible || snapshot.buffer !== buffer || (this.page_top === undefined && buffer.viewportY >= buffer.baseY)) {
        this.updatePosition();
        return;
      }
      const base = snapshot.anchor && !snapshot.anchor.isDisposed ? snapshot.anchor.line + 1
        : snapshot.anchor?.isDisposed ? buffer.baseY - buffer.length : snapshot.base;
      for (let row = buffer.length - 1; row >= Math.max(0, base); row--) {
        const value = lineText(buffer, row);
        if (value !== snapshot.rows[row - base] && value.trim()) {
          this.has_text = true;
          this.publish(UNREAD_OUTPUT, this.page_top === undefined ? 0 : buffer.baseY - this.page_top);
          return;
        }
      }
      this.updatePosition();
    } finally {
      snapshot?.anchor?.dispose();
    }
  }

  jump(): void {
    if (!this.status.above_latest || !this.terminal) return;
    this.terminal.scrollToBottom();
    this.updatePosition();
  }

  private updatePosition(): void {
    if (this.restoring) return;
    const terminal = this.terminal;
    const buffer = terminal?.buffer.active;
    if (buffer?.type === "normal" && this.page_top !== undefined) {
      this.publish(this.status.new_output ? UNREAD_OUTPUT : REVIEWING_OUTPUT, buffer.baseY - this.page_top);
      return;
    }
    if (!terminal || !buffer || buffer.type !== "normal" || buffer.viewportY >= buffer.baseY) {
      this.publish(AT_LATEST_OUTPUT);
      return;
    }
    if (!this.has_text) this.has_text = hasText(buffer, buffer.viewportY, buffer.viewportY + terminal.rows)
      || hasText(buffer, buffer.baseY, buffer.length);
    if (!this.has_text) this.publish(AT_LATEST_OUTPUT);
    else if (!this.status.new_output) this.publish(REVIEWING_OUTPUT, buffer.baseY - buffer.viewportY);
  }

  private publish(status: LatestOutputStatus, distance = 0): void {
    if (status === this.status && distance === this.review_distance) return;
    this.status = status;
    this.review_distance = distance;
    this.onChange();
  }
}
