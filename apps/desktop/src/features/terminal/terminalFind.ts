import type { IBuffer, IBufferLine, IBufferRange, IDisposable, IMarker, Terminal } from "@xterm/xterm";
import { findMap, nearestMatch, sameFindMap, type FindMap } from "./findMap";

export const FIND_REVEAL_EVENT = "ctmux-find-reveal";

export interface TerminalFindQuery {
  term: string;
  case_sensitive?: boolean;
  whole_word?: boolean;
}

const EMPTY_QUERY = { term: "", case_sensitive: false, whole_word: false };

export interface TerminalFindStatus {
  total: number;
  current: number;
  searching: boolean;
  map?: FindMap;
}

const EMPTY_STATUS: TerminalFindStatus = { total: 0, current: 0, searching: false };
const LIVE_UPDATE_DELAY = 100;
const SLICE_ROWS = 128;
const SLICE_MS = 5;
const MAX_VISIBLE_HIGHLIGHTS = 512;

// Keep two numeric cell coordinates per result. Scrollback may contain many
// more matches than there are visible cells, so only the viewport is painted.
class Matches {
  private cells: number[] = [];
  private first = 0;

  get length(): number { return this.cells.length / 2 - this.first; }
  start(index: number): number { return this.cells[(this.first + index) * 2]; }
  end(index: number): number { return this.cells[(this.first + index) * 2 + 1]; }
  add(start: number, end: number): void { this.cells.push(start, end); }

  lowerBound(cell: number, use_end = false): number {
    let left = 0;
    let right = this.length;
    while (left < right) {
      const index = Math.floor((left + right) / 2);
      const position = use_end ? this.end(index) : this.start(index);
      if (position < cell) left = index + 1;
      else right = index;
    }
    return left;
  }

  retain(first: number, end: number): void {
    this.cells.length = (this.first + end) * 2;
    this.first += first;
    if (this.first > this.length) {
      this.cells = this.cells.slice(this.first * 2);
      this.first = 0;
    }
  }
}

interface SearchIndex {
  buffer: IBuffer;
  columns: number;
  rows: number;
  anchor: IMarker | undefined;
  anchor_row: number;
  mutable_start: number;
  matches: Matches;
}

interface TextCells {
  text: string;
  start(index: number): number;
  end(index: number): number;
}

interface Scan {
  index: SearchIndex;
  first: number;
  next: number;
  end: number;
  live_boundary: number;
  mutable_start: number;
  logical_start: number;
  overlap: TextCells | null;
  matches: Matches;
}

function normalizeForSearch(text: string, case_sensitive: boolean): string {
  const normalized = text.normalize("NFC");
  return case_sensitive ? normalized : normalized.toLowerCase().replace(/ς/g, "σ");
}

function rowColumns(line: IBufferLine, next: IBufferLine | undefined, columns: number): number {
  if (!next?.isWrapped || next.getCell(0)?.getWidth() !== 2) return columns;
  const last = line.getCell(columns - 1);
  // xterm leaves an empty width-one cell when a wide character cannot fit.
  return last?.getWidth() === 1 && last.getChars() === "" ? columns - 1 : columns;
}

function textCells(
  buffer: IBuffer, line: IBufferLine, columns: number, trim: boolean, offset: number, case_sensitive: boolean,
): TextCells {
  const literal = line.translateToString(trim, 0, columns);
  if (/^[\x20-\x7e]*$/.test(literal)) return {
    text: case_sensitive ? literal : literal.toLowerCase(),
    start: (index) => offset + index,
    end: (index) => offset + index + 1,
  };

  const starts: number[] = [];
  const ends: number[] = [];
  const reusable = buffer.getNullCell();
  let text = "";
  let consumed = 0;
  for (let column = 0; column < columns && consumed < literal.length; column++) {
    const cell = line.getCell(column, reusable);
    const width = cell?.getWidth() ?? 1;
    if (width === 0) continue;
    const chars = cell?.getChars() || " ";
    consumed += chars.length;
    const normalized = normalizeForSearch(chars, case_sensitive);
    text += normalized;
    for (let index = 0; index < normalized.length; index++) {
      starts.push(offset + column);
      ends.push(offset + column + width);
    }
  }
  return { text, start: (index) => starts[index], end: (index) => ends[index] };
}

function wholeWord(text: string, first: number, end: number): boolean {
  // Two UTF-16 units on each side include a full neighboring code point.
  return !/[\p{L}\p{M}\p{N}_]$/u.test(text.slice(Math.max(0, first - 2), first)) &&
    !/^[\p{L}\p{M}\p{N}_]/u.test(text.slice(end, end + 2));
}

function scanRow(scan: Scan, row: number, shift: number, query: Required<TerminalFindQuery>): void {
  const { term, case_sensitive, whole_word } = query;
  const { buffer, columns } = scan.index;
  const line = buffer.getLine(row + shift);
  if (!line?.isWrapped) {
    scan.logical_start = row;
    scan.overlap = null;
  }
  if (row === scan.live_boundary) scan.mutable_start = scan.logical_start;
  if (!line) return;

  const next = buffer.getLine(row + shift + 1);
  const cells = textCells(buffer, line, rowColumns(line, next, columns), !next?.isWrapped, row * columns, case_sensitive);
  const overlap = scan.overlap;
  const previous_length = overlap?.text.length ?? 0;
  const text = (overlap?.text ?? "") + cells.text;
  const start = (index: number) => index < previous_length ? overlap!.start(index) : cells.start(index - previous_length);
  const end = (index: number) => index < previous_length ? overlap!.end(index) : cells.end(index - previous_length);
  // On a soft wrap the next row decides whether a word ends at the margin.
  // Revisit that one possible match, skipping hits already checked in the overlap.
  const from = Math.max(0, previous_length - term.length);
  for (let index = text.indexOf(term, from); index >= 0; index = text.indexOf(term, index + 1)) {
    const after = index + term.length;
    if (whole_word && next?.isWrapped && after === text.length) break;
    if (whole_word && !wholeWord(text, index, after)) continue;
    const first = start(index);
    const last = end(after - 1);
    // Different UTF-16 positions can identify the same combined xterm cell.
    const previous = scan.matches.length - 1;
    if (previous < 0 || scan.matches.start(previous) !== first || scan.matches.end(previous) !== last)
      scan.matches.add(first, last);
  }

  scan.overlap = null;
  const overlap_length = whole_word ? term.length + 2 : term.length - 1;
  if (!overlap_length || !next?.isWrapped) return;
  const carry = Math.max(0, text.length - overlap_length);
  const starts: number[] = [];
  const ends: number[] = [];
  for (let index = carry; index < text.length; index++) {
    starts.push(start(index));
    ends.push(end(index));
  }
  scan.overlap = { text: text.slice(carry), start: (index) => starts[index], end: (index) => ends[index] };
}

export class TerminalFind {
  private terminal: Terminal | null = null;
  private query = EMPTY_QUERY;
  private status = EMPTY_STATUS;
  private readonly listeners = new Set<(status: TerminalFindStatus) => void>();
  private index: SearchIndex | null = null;
  private scan: Scan | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private repaint: number | null = null;
  private scroll: IDisposable | null = null;
  private overlay: HTMLDivElement | null = null;
  private current = -1;
  private resume_range?: IBufferRange;
  private dirty = false;
  private reveal_on_publish = false;
  private reveal_on_paint = false;
  private selected: { range: IBufferRange; index: SearchIndex; shift: number } | undefined;

  getStatus = (): TerminalFindStatus => this.status;
  searching(terminal: Terminal): boolean { return terminal === this.terminal && !!this.query.term; }
  subscribe = (listener: (status: TerminalFindStatus) => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  setTerminal(terminal: Terminal | null): void {
    if (terminal === this.terminal) return;
    this.reset();
    this.terminal = terminal;
    if (this.query.term && terminal) this.start();
    else this.publish(EMPTY_STATUS);
  }

  selectedRange(): IBufferRange | undefined {
    return this.selected?.range;
  }

  find({ term, case_sensitive = false, whole_word = false }: TerminalFindQuery, resume_range?: IBufferRange): void {
    const next = normalizeForSearch(term, case_sensitive);
    if (next === this.query.term && case_sensitive === this.query.case_sensitive && whole_word === this.query.whole_word) return;
    this.reset();
    this.query = { term: next, case_sensitive, whole_word };
    this.resume_range = resume_range;
    if (next && this.terminal) this.start();
    else this.publish(EMPTY_STATUS);
  }

  changed(terminal: Terminal, resize = false): void {
    if (terminal !== this.terminal || !this.query.term) return;
    if (resize) {
      this.reset();
      this.start();
      return;
    }
    this.dirty = true;
    this.schedule(LIVE_UPDATE_DELAY);
  }

  navigate(direction: 1 | -1): void {
    this.move((index) => (this.current + direction + index.matches.length) % index.matches.length);
  }

  jumpToMatch(position: number): void {
    if (!Number.isSafeInteger(position) || position < 1 || position > (this.index?.matches.length ?? 0)) return;
    this.move(() => position - 1);
  }

  seek(position: number): void {
    if (!Number.isFinite(position)) return;
    this.move(({ matches, columns, buffer }, shift) =>
      nearestMatch(matches, (position * buffer.length - shift) * columns));
  }

  private move(target: (index: SearchIndex, shift: number) => number): void {
    const index = this.index;
    if (!index?.matches.length) return;
    const shift = this.shift(index);
    if (shift === null) return;
    this.current = target(index, shift);
    this.reveal();
    this.publishResults(index, shift);
    this.schedulePaint();
  }

  dispose(): void {
    this.reset();
    this.query = EMPTY_QUERY;
    this.terminal = null;
    this.listeners.clear();
    this.status = EMPTY_STATUS;
  }

  private start(): void {
    this.reveal_on_publish = true;
    this.scroll = this.terminal!.onScroll(() => this.schedulePaint());
    this.publish({ total: 0, current: 0, searching: true });
    this.schedule(0);
  }

  private reset(): void {
    this.resume_range = undefined;
    if (this.timer !== null) clearTimeout(this.timer);
    if (this.repaint !== null) cancelAnimationFrame(this.repaint);
    this.timer = null;
    this.repaint = null;
    this.scroll?.dispose();
    this.scroll = null;
    this.overlay?.remove();
    this.overlay = null;
    this.clearSelection();
    this.discardIndex();
    this.current = -1;
    this.dirty = false;
    this.reveal_on_publish = false;
    this.reveal_on_paint = false;
  }

  private discardIndex(): void {
    this.index?.anchor?.dispose();
    if (this.scan?.index !== this.index) this.scan?.index.anchor?.dispose();
    this.index = null;
    this.scan = null;
  }

  private publishResults({ matches, buffer, columns, rows }: SearchIndex, shift: number): void {
    const map = matches.length > 1 && buffer.length > rows
      ? findMap(matches, this.current, -shift * columns, buffer.length * columns)
      : undefined;
    this.publish({ total: matches.length, current: this.current + 1, searching: !!this.scan, map });
  }

  private publish(status: TerminalFindStatus): void {
    if (status.total === this.status.total && status.current === this.status.current &&
        status.searching === this.status.searching && sameFindMap(status.map, this.status.map)) return;
    this.status = status;
    this.listeners.forEach((listener) => listener(status));
  }

  private shift(index: SearchIndex): number | null {
    const terminal = this.terminal;
    if (!terminal || terminal.buffer.active !== index.buffer || terminal.cols !== index.columns || terminal.rows !== index.rows) return null;
    if (!index.anchor) return index.buffer.baseY === 0 ? 0 : null;
    const shift = index.anchor.line - index.anchor_row;
    return !index.anchor.isDisposed && shift <= 0 ? shift : null;
  }

  private createIndex(terminal: Terminal): SearchIndex {
    const buffer = terminal.buffer.active;
    const anchor_row = buffer.baseY - 1;
    const anchor = buffer.type === "normal" && anchor_row >= 0 ? terminal.registerMarker(-buffer.cursorY - 1) : undefined;
    return { buffer, anchor, anchor_row, columns: terminal.cols, rows: terminal.rows, mutable_start: 0, matches: new Matches() };
  }

  private schedule(delay: number): void {
    if (this.timer !== null) return;
    this.timer = setTimeout(() => {
      this.timer = null;
      this.advance();
    }, delay);
  }

  private advance(): void {
    if (!this.terminal || !this.query.term) return;
    if (!this.scan) {
      let shift = this.index ? this.shift(this.index) : null;
      if (shift === null) this.discardIndex();
      const index = this.index ?? this.createIndex(this.terminal);
      shift ??= 0;
      const first = Math.max(-shift, index.mutable_start);
      this.scan = {
        index, first, next: first, end: index.buffer.length - shift,
        live_boundary: index.buffer.baseY - shift, mutable_start: first, logical_start: first,
        overlap: null, matches: new Matches(),
      };
      this.dirty = false;
    }

    const scan = this.scan;
    const shift = this.shift(scan.index);
    if (shift === null) {
      this.discardIndex();
      this.schedule(0);
      return;
    }
    if (scan.next + shift < 0) {
      scan.next = -shift;
      scan.logical_start = scan.next;
      scan.overlap = null;
    }
    const deadline = performance.now() + SLICE_MS;
    const end = Math.min(scan.end, scan.next + SLICE_ROWS);
    while (scan.next < end) {
      scanRow(scan, scan.next++, shift, this.query);
      if (performance.now() >= deadline) break;
    }
    if (scan.next < scan.end) {
      this.schedule(0);
      return;
    }
    this.commit(scan, shift);
  }

  private commit(scan: Scan, shift: number): void {
    const { index } = scan;
    const { columns, buffer } = index;
    const viewport_start = (buffer.viewportY - shift) * columns;
    const had_current = this.current >= 0 && this.current < index.matches.length;
    const previous = had_current ? index.matches.start(this.current) : viewport_start;
    const previous_end = had_current ? index.matches.end(this.current) : null;
    const start = -shift * columns;
    const retained = index.matches.lowerBound(scan.first * columns);
    const oldest = index.matches.lowerBound(start);
    const new_hits = scan.matches.lowerBound(start);
    if (retained <= oldest) {
      scan.matches.retain(new_hits, scan.matches.length);
      index.matches = scan.matches;
    } else {
      index.matches.retain(oldest, retained);
      for (let hit = new_hits; hit < scan.matches.length; hit++)
        index.matches.add(scan.matches.start(hit), scan.matches.end(hit));
    }
    const matches = index.matches;
    index.mutable_start = scan.mutable_start;
    this.index = index;
    this.scan = null;
    this.current = Math.min(matches.lowerBound(previous), matches.length - 1);
    // A restored position is a hint. If the terminal changed while hidden,
    // use the viewport match unless both ends still identify a real result.
    const selection = this.reveal_on_publish && (this.resume_range ?? this.terminal?.getSelectionPosition());
    this.resume_range = undefined;
    if (selection && matches.length) {
      const first = (selection.start.y - shift) * columns + selection.start.x;
      const last = (selection.end.y - shift) * columns + selection.end.x;
      const hit = matches.lowerBound(first);
      if (hit < matches.length && matches.start(hit) === first && matches.end(hit) === last)
        this.current = hit;
    }
    if (this.current >= 0 && this.reveal_on_publish) this.reveal();
    else if (!had_current || matches.start(this.current) !== previous || matches.end(this.current) !== previous_end)
      this.clearSelection();
    this.reveal_on_publish = false;
    this.publishResults(index, shift);
    this.schedulePaint();
    if (this.dirty) this.schedule(LIVE_UPDATE_DELAY);
  }

  private reveal(): void {
    const terminal = this.terminal;
    const index = this.index;
    if (!terminal || !index || this.current < 0) return;
    const shift = this.shift(index);
    if (shift === null) return;
    const { columns, matches, buffer } = index;
    const start = matches.start(this.current) + shift * columns;
    const end = matches.end(this.current) + shift * columns;
    if (start < 0 || end > buffer.length * columns) return;
    const row = Math.floor(start / columns);
    terminal.select(start % columns, row, end - start);
    const range = terminal.getSelectionPosition();
    this.selected = range ? { range, index, shift } : undefined;
    if (row < buffer.viewportY || row >= buffer.viewportY + terminal.rows)
      terminal.scrollToLine(Math.max(0, row - Math.floor(terminal.rows / 3)));
    this.reveal_on_paint = true;
  }

  private clearSelection(): void {
    const before = this.selected;
    this.selected = undefined;
    if (!before) return;
    const after = this.terminal?.getSelectionPosition();
    const scrollback_shift = (this.shift(before.index) ?? before.shift) - before.shift;
    if (after && before.range.start.x === after.start.x && before.range.start.y + scrollback_shift === after.start.y &&
        before.range.end.x === after.end.x && before.range.end.y + scrollback_shift === after.end.y)
      this.terminal?.clearSelection();
  }

  private schedulePaint(): void {
    if (this.repaint !== null) return;
    this.repaint = requestAnimationFrame(() => {
      this.repaint = null;
      this.paint();
    });
  }

  private paint(): void {
    const reveal = this.reveal_on_paint;
    this.reveal_on_paint = false;
    this.overlay?.remove();
    this.overlay = null;
    const index = this.index;
    const terminal = this.terminal;
    const screen = terminal?.element?.querySelector<HTMLElement>(".xterm-screen");
    if (!index || !terminal || !screen || !index.matches.length) return;
    const shift = this.shift(index);
    if (shift === null) return;
    const { columns, matches } = index;
    const first = index.buffer.viewportY - shift;
    const limit = first + terminal.rows;
    const document = screen.ownerDocument;
    const overlay = document.createElement("div");
    overlay.className = "terminal-find-overlay";
    overlay.setAttribute("aria-hidden", "true");
    Object.assign(overlay.style, { position: "absolute", inset: "0", pointerEvents: "none", zIndex: "6", overflow: "hidden" });

    const paint = (start: number, end: number, current: boolean) => {
      if (start >= end) return;
      const start_row = Math.floor(start / columns);
      const end_row = Math.floor((end - 1) / columns);
      for (let row = Math.max(start_row, first); row <= Math.min(end_row, limit - 1); row++) {
        const left = row === start_row ? start % columns : 0;
        const line = index.buffer.getLine(row + shift);
        const right = row === end_row ? (end - 1) % columns + 1
          : line ? rowColumns(line, index.buffer.getLine(row + shift + 1), columns) : columns;
        if (right <= left) continue;
        const rect = document.createElement("div");
        rect.className = current ? "terminal-find-highlight terminal-find-current" : "terminal-find-highlight";
        Object.assign(rect.style, {
          position: "absolute", left: `${left / columns * 100}%`, width: `${(right - left) / columns * 100}%`,
          top: `${(row - first) / terminal.rows * 100}%`, height: `${100 / terminal.rows}%`,
        });
        overlay.append(rect);
        if (overlay.childElementCount >= MAX_VISIBLE_HIGHLIGHTS) break;
      }
    };
    if (this.current >= 0) paint(matches.start(this.current), matches.end(this.current), true);
    // Matches can overlap (e.g. "ana" in "banana"). Tint each cell once
    // and keep the current selection clear of every other highlight.
    let covered = first * columns;
    for (let hit = matches.lowerBound(first * columns + 1, true); hit < matches.length &&
      matches.start(hit) < limit * columns && overlay.childElementCount < MAX_VISIBLE_HIGHLIGHTS; hit++) {
      const end = matches.end(hit);
      if (hit !== this.current) {
        const until = hit < this.current ? Math.min(end, matches.start(this.current)) : end;
        paint(Math.max(covered, matches.start(hit)), until, false);
      }
      covered = end;
    }
    if (overlay.childElementCount) {
      screen.append(overlay);
      this.overlay = overlay;
      // Let the outer pane reveal the first visible segment after xterm has scrolled.
      if (reveal) overlay.querySelector(".terminal-find-current")?.dispatchEvent(new Event(FIND_REVEAL_EVENT, { bubbles: true }));
    }
  }
}
