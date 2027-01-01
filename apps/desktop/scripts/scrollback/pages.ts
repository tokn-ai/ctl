import { Terminal } from "@xterm/xterm";
import type { TerminalHistoryRow } from "../../src/lib/types";
import { historyRowAnsi } from "../../src/features/terminal/historyStyle";
import { VirtualRows } from "./virtualRows";

export const width = 80, height = 24, depth = 10_000, tail = 256;
export const join = depth - tail;
export type Reader = "full" | "xterm" | "direct";
export type Read = (first: number, count: number) => Promise<TerminalHistoryRow[]>;

export const stride = 384;
type Stage = { mount: HTMLElement; terminal: Terminal };
type Page = { number: number; first: number; rows: TerminalHistoryRow[]; stage?: Stage };

/** Both bounded readers use the same two slots and one outstanding read.
 * The driver supplies a single immutable snapshot and serializes moves. */
export class Pages {
  private readonly layer = document.createElement("div");
  private readonly direct?: VirtualRows;
  private current?: Page;
  private spare?: Page;
  private pending?: Promise<Page>;
  private top = join;
  private readonly stages: Stage[] = [];
  rendered = 0;

  constructor(
    host: HTMLElement, readonly live: Terminal, readonly reader: Reader,
    private readonly read: Read, private readonly prefetch: boolean,
  ) {
    if (reader === "full") return;
    this.layer.className = "terminal-find-page";
    host.append(this.layer);
    if (reader === "direct") this.direct = new VirtualRows(this.layer, live);
  }

  get terminal() { return this.reader === "full" ? this.live : this.current?.stage?.terminal; }
  get first() { return this.current?.first ?? 0; }
  get element() {
    return this.direct?.element ?? this.terminal!.element!.querySelector<HTMLElement>(".xterm-rows")!;
  }

  async show(top: number) {
    if (this.reader === "full") return this.live.scrollToLine(top);
    const number = Math.floor(top / stride);
    if (this.current?.number !== number) {
      await this.finishRead();
      const next = this.spare?.number === number ? this.spare : await this.load(number);
      this.spare = this.current;
      this.current = next;
    }
    const { first, rows, stage } = this.current;
    if (stage) {
      stage.terminal.scrollToLine(top - first);
      stage.mount.style.visibility = "visible";
      if (this.spare?.stage) this.spare.stage.mount.style.visibility = "hidden";
    } else {
      this.direct!.show(top, first, rows);
    }

    const delta = top - this.top;
    this.top = top;
    if (!this.prefetch || this.pending || !delta || Math.abs(delta) > height) return;
    const next = number + Math.sign(delta);
    const distance = delta < 0 ? top % stride : stride - top % stride;
    if (distance <= 3 * height && next >= 0 && next * stride < join && this.spare?.number !== next) {
      this.pending = this.load(next);
    }
  }

  async finishRead() {
    if (!this.pending) return;
    this.spare = await this.pending;
    this.pending = undefined;
  }

  private async load(number: number): Promise<Page> {
    // Include the viewport and one screen of context on either side.
    // Adjacent moves only transfer the non-overlapping part.
    const first = Math.max(0, number * stride - height);
    const end = Math.min(join, (number + 1) * stride) + 2 * height;
    const old = this.current;
    const oldEnd = old ? old.first + old.rows.length : 0;
    const reuse = this.spare?.stage;
    this.spare = undefined;
    let rows;
    if (old && first < old.first && end > old.first) {
      rows = [...await this.read(first, old.first - first), ...old.rows.slice(0, end - old.first)];
    } else if (old && first >= old.first && first < oldEnd) {
      rows = [...old.rows.slice(first - old.first), ...await this.read(oldEnd, end - oldEnd)];
    } else {
      rows = await this.read(first, end - first);
    }
    const stage = this.reader === "xterm" ? reuse ?? this.create() : undefined;
    if (stage) {
      const terminal = stage.terminal;
      if (reuse) terminal.reset();
      const text = "\x1b[?25l" + rows.map((row, i) => historyRowAnsi(row) +
        (row.wrapped || i === rows.length - 1 ? "" : "\r\n")).join("");
      await new Promise<void>(resolve => terminal.write(text, resolve));
      if (terminal.buffer.normal.length !== rows.length) throw Error("Invalid projected page");
      this.rendered += rows.length;
    }
    return { first, number, rows, stage };
  }

  private create() {
    if (this.stages.length >= 2) throw Error("Unbounded terminals");
    const { fontFamily, fontSize, fontWeight, fontWeightBold, lineHeight, letterSpacing, theme } = this.live.options;
    const terminal = new Terminal({
      cols: width, rows: height, scrollback: 512 - height, disableStdin: true, cursorBlink: false,
      fontFamily, fontSize, fontWeight, fontWeightBold, lineHeight, letterSpacing, theme,
    });
    const mount = document.createElement("div");
    mount.className = "terminal-find-page";
    mount.style.visibility = "hidden";
    this.layer.append(mount);
    terminal.open(mount);
    const stage = { terminal, mount };
    this.stages.push(stage);
    return stage;
  }

  highlight(start: number, end: number) {
    const terminal = this.terminal;
    if (!terminal) return this.direct!.highlight(start, end);
    const from = Math.max(start, this.first * width);
    const to = Math.min(end, (this.first + terminal.buffer.normal.length) * width);
    terminal.select(from % width, Math.floor(from / width) - this.first, to - from);
  }

  async *selection(first: number, end: number) {
    await this.finishRead();
    const cache = [this.current, this.spare];
    while (first < end) {
      const page = cache.find(p => p && first >= p.first && first < p.first + p.rows.length);
      const stop = Math.min(end, ...cache.map(p => p && p.first > first ? p.first : end));
      const lines = page ? page.rows.slice(first - page.first, end - page.first)
        : await this.read(first, Math.min(512, stop - first));
      first += lines.length;
      yield lines;
    }
  }

  async dispose() {
    await this.finishRead();
    for (const stage of this.stages) stage.terminal.dispose();
    this.layer.remove();
  }
}
