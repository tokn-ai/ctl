import { Terminal, type IBufferRange, type IDisposable } from "@xterm/xterm";
import type { TerminalHistoryRow } from "../../lib/types";
import type { TerminalFindQuery } from "./terminalFind";
import type { FindLease } from "./HistoryWindow";
import { historyRowAnsi } from "./historyStyle";

interface Page {
  terminal: Terminal;
  mount: HTMLElement;
  first: number;
  count: number;
  selection?: IBufferRange;
  dispose(): void;
}

// Only saved results use Unicode scalar offsets. Convert those offsets on
// the rendered page, using xterm's actual wide and combined cells.
function pageCell(page: Page, position: number, end: boolean): number {
  if (position >= 0 && (!end || position > 0)) return position;
  const cols = page.terminal.cols;
  const index = position - Number(end);
  const row = Math.floor(index / cols);
  const line = page.terminal.buffer.normal.getLine(row - page.first);
  if (!line) return position;
  let scalar = index - row * cols;
  const cell = page.terminal.buffer.normal.getNullCell();
  for (let x = 0; x < cols; x++) {
    line.getCell(x, cell);
    const width = cell.getWidth();
    if (!width) continue;
    const text = cell.getChars();
    scalar -= text.length > 1 ? [...text].length : 1;
    if (scalar < 0) return row * cols + x + (end ? width : 0);
  }
  return position;
}

export class HistoryFind {
  private readonly marker;
  private readonly size;
  private version = 0;
  private cancel?: () => void;
  private page?: Page;
  private pending?: Promise<void>;

  constructor(
    private readonly host: HTMLElement,
    readonly live: Terminal,
    private readonly lease: FindLease,
    private readonly snapshot_id: string,
    readonly prefix: number,
    private readonly tail: number,
    private readonly limit: number,
    private readonly prepare: (terminal: Terminal) => IDisposable,
    private readonly changed: () => void,
    readonly fallback: () => void,
  ) {
    const buffer = live.buffer.normal;
    // The presenter proved that the original suffix survived checkpoint
    // replay. Any subsequent eviction of its first row breaks that proof.
    this.marker = live.registerMarker(-buffer.baseY - buffer.cursorY);
    this.size = { cols: live.cols, rows: live.rows };
  }

  get valid(): boolean {
    return this.live.buffer.active.type === "normal" && this.live.cols === this.size.cols &&
      this.live.rows === this.size.rows && !this.marker.isDisposed && this.marker.line === 0;
  }

  get available(): number { return Math.max(0, Math.min(this.prefix, this.limit - this.live.buffer.normal.baseY)); }
  get visible(): Terminal | undefined { return this.page?.terminal; }
  get first(): number { return this.page?.first ?? 0; }
  get top(): number { return this.first + (this.visible ?? this.live).buffer.normal.viewportY; }

  cell(position: number, end = false): number {
    return this.page ? pageCell(this.page, position, end) : position;
  }

  async search(query: Required<TerminalFindQuery>): Promise<number[]> {
    const result = await this.lease.read(this.lease.id, { kind: "search", snapshot_id: this.snapshot_id, ...query });
    if (!result || !("ranges" in result)) throw Error("History search unavailable");
    return result.ranges;
  }

  // Closing Find keeps the reader's position without keeping a Rust window.
  freeze(): void {
    this.version++;
    this.cancel?.();
    const page = this.page;
    const before = page?.selection;
    const after = page?.terminal.getSelectionPosition();
    if (page && before && after && before.start.x === after.start.x && before.start.y === after.start.y &&
        before.end.x === after.end.x && before.end.y === after.end.y) page.terminal.clearSelection();
  }

  hide(): void {
    this.freeze();
    const previous = this.page;
    this.page = undefined;
    if (previous) {
      previous.dispose();
      this.changed();
    }
  }

  dispose(): void {
    this.hide();
    this.marker.dispose();
  }

  // Coalesce quick next/previous clicks. Never commit a page after another
  // result, query, attachment or checkpoint has superseded it.
  async reveal(start: number, end: number): Promise<boolean> {
    const version = ++this.version;
    this.cancel?.();
    if (this.pending) await this.pending.catch(() => {});
    if (version !== this.version || !this.valid) return false;
    const { cols, rows } = this.size;
    const row = Math.floor(start / cols);
    const last = Math.floor((end - 1) / cols);
    const top = Math.max(-this.available, row - Math.floor(rows / 3));
    const bottom = Math.max(last + 1, top + rows);
    if (row < -this.available || last >= 0) return false;
    const current = this.page;
    if (!current || top <= current.first || bottom >= current.first + current.count) {
      const first = Math.max(-this.available, top - rows);
      const count = Math.min(this.tail - first, bottom + rows - first);
      const load = this.load(version, first, count, top);
      this.pending = load;
      try {
        await load;
      } finally {
        if (this.pending === load) this.pending = undefined;
      }
    }
    const page = this.page;
    if (!page || version !== this.version || !this.valid || row < -this.available) return false;
    const from = this.cell(start);
    const to = this.cell(end, true);
    page.terminal.select(from - row * cols, row - page.first, to - from);
    page.selection = page.terminal.getSelectionPosition();
    page.terminal.scrollToLine(top - page.first);
    this.changed();
    return true;
  }

  private async load(version: number, first: number, count: number, top: number): Promise<void> {
    const result = await this.lease.read(this.lease.id, {
      kind: "page", snapshot_id: this.snapshot_id, first: this.prefix + first, count,
    });
    if (version !== this.version) return;
    if (!this.valid || !result || !("rows" in result) || result.rows.length !== count) {
      throw Error("History page unavailable");
    }
    const next = this.create(first, result.rows);
    try {
      const painted = await this.paint(next, result.rows, top, version);
      if (version !== this.version) return;
      if (!this.valid || !painted || top < -this.available) throw Error("Invalid history page");
      this.page?.dispose();
      this.page = next;
      next.mount.style.visibility = "visible";
    } finally {
      if (this.page !== next) next.dispose();
    }
  }

  private create(first: number, rows: TerminalHistoryRow[]): Page {
    const { fontFamily, fontSize, fontWeight, fontWeightBold, lineHeight, letterSpacing, theme } = this.live.options;
    const terminal = new Terminal({
      ...this.size, scrollback: rows.length + 1 - this.size.rows,
      fontFamily, fontSize, fontWeight, fontWeightBold, lineHeight, letterSpacing, theme,
      disableStdin: true, cursorBlink: false,
    });
    const mount = document.createElement("div");
    mount.className = "terminal-find-page";
    mount.style.visibility = "hidden";
    this.host.append(mount);
    let links: IDisposable | undefined;
    const dispose = () => {
      links?.dispose();
      terminal.dispose();
      mount.remove();
    };
    try {
      // WebKit needs the viewport to be laid out before the page is written.
      terminal.open(mount);
      links = this.prepare(terminal);
      return { first, count: rows.length, terminal, mount, dispose };
    } catch (error) {
      dispose();
      throw error;
    }
  }

  private paint(page: Page, rows: TerminalHistoryRow[], top: number, version: number): Promise<boolean> {
    const { terminal, first } = page;
    const source = "\x1b[?25l" + rows.map((row, i) => historyRowAnsi(row) +
      (row.wrapped || i + 1 === rows.length ? "" : "\r\n")).join("");
    return new Promise(resolve => {
      let listener: IDisposable | undefined;
      const finish = (ok: boolean) => {
        clearTimeout(timer);
        listener?.dispose();
        this.cancel = undefined;
        resolve(ok);
      };
      const timer = setTimeout(() => finish(false), 1500);
      this.cancel = () => finish(false);
      terminal.write(source, () => {
        if (this.version !== version || !this.cancel) return;
        if (terminal.buffer.normal.length !== rows.length) return finish(false);
        terminal.scrollToLine(top - first);
        listener = terminal.onRender(() => finish(terminal.buffer.normal.viewportY === top - first));
        terminal.refresh(0, terminal.rows - 1);
      });
    });
  }
}
