import type { AdvanceEvent, HistoryReadyEvent, TerminalHistoryRow, TerminalSize } from "../../lib/types";
import { MAX_HISTORY_ROWS, type WindowCoverage } from "./HistoryWindow";
import type { HistoryAnchor } from "./historyBuffer";
import { historyRowAnsi } from "./historyStyle";

const HISTORY_BATCH_BYTES = 64 * 1024;
// Leave room for UTF-8 expansion. writeStage still caps each parser write in bytes.
const HISTORY_BATCH_CHARS = 60 * 1024;
const HISTORY_FORMAT_MS = 4;
const RECENT_HISTORY_BYTES = 16 * 1024;
const MAX_REPLAY_BYTES = 1024 * 1024;
const encoder = new TextEncoder();
const home = encoder.encode("\u001b[0m\u001b[H");
// CAN cancels a partial escape sequence and flushes any partial UTF-8 before
// RIS resets both the parser and terminal. The public JS reset leaves those
// input states intact, so it cannot safely replace a streamed checkpoint.
const reset = encoder.encode("\u0018\u001bc");
const homeBeforeResize = encoder.encode("\x18\x1b[?6l\x1b[H");

/** Reset the live grid without RIS, which would discard the saved lines too. */
function resetScreen(columns: number): Uint8Array {
  // Cancel partial input, return to primary, drop mouse tracking/encoding and
  // use DECSTR to reset the margins, pen, saved cursor, charsets and modes.
  // DECSTR leaves newline mode and custom tab stops in place.
  let sequence = "\x18\x1b[?1047;1000;1006l\x1b[!p\x1b[20l\x1b[3g";
  for (let column = 1; column <= columns; column += 8) sequence += `\x1b[${column}G\x1bH`;
  // ED from home only erases the screen, even with scrollOnEraseInDisplay.
  return encoder.encode(sequence + "\x1b[H\x1b[J");
}

function concatenate(chunks: Uint8Array[]): Uint8Array {
  const bytes = new Uint8Array(chunks.reduce((length, chunk) => length + chunk.length, 0));
  let offset = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, offset);
    offset += chunk.length;
  }
  return bytes;
}

export interface ProposedDimensions {
  columns: number;
  rows: number;
}

export interface TerminalAdapter {
  prepareDisplay?(): void;
  refresh?(): void;
  copyLines?(): string[];
  copyPrimaryRows?(): TerminalHistoryRow[];
  anchorHistory?(suffix: number, available: number): HistoryAnchor | undefined;
  historyBytes?(): number;
  activate?(scrollback_offset?: number, aligned?: boolean): void;
  viewportOffset?(): number;
  scrollbackDepth?(): number | null;
  write(data: Uint8Array, callback: () => void, live_output?: boolean): void;
  resize(columns: number, rows: number): void;
  dispose(): void;
  focus?(): void;
  proposeDimensions?(): ProposedDimensions | null;
  cellDimensions?(): { width: number; height: number } | null;
}

export interface TerminalAdapterOptions {
  background?: boolean;
  scrollback_limit?: number;
}

export type TerminalAdapterFactory = (terminalSize: TerminalSize, options?: TerminalAdapterOptions) => TerminalAdapter;

export interface HistoryPresentation {
  terminal_size: TerminalSize;
  rows: TerminalHistoryRow[];
  payload: Uint8Array;
  input_prefix: Uint8Array;
  sequence: string;
  snapshot_id: string;
  scrollback_limit: string;
}

export type HistoryReady = Pick<HistoryReadyEvent, "snapshot_id" | "rows" | "find_prefix">;
type HistoryBase = Omit<HistoryPresentation, "rows"> & {
  anchor?: HistoryAnchor;
  empty: boolean;
};

export type HistoryCoverage =
  | WindowCoverage
  | { preview_terminal_id: string; generation?: string; total_rows?: never };

interface HistoryStage {
  adapter: TerminalAdapter;
  generation: number;
  cancelled: boolean;
  valid?: () => boolean;
  preview_rows?: TerminalHistoryRow[];
}

interface PreviewPosition {
  clipped_rows: number;
  awaiting_rows: boolean;
}

// Cached rows contain literal cell text, never terminal commands. Reject
// controls rather than letting a malformed snapshot mutate the staged parser.
function literalRow(text: string): string {
  if (/[\u0000-\u001f\u007f-\u009f]/.test(text)) throw new Error("Invalid control character in terminal history");
  return text;
}

function recentHistory(lines: string[]): string[] {
  let bytes = 0;
  let first = lines.length;
  while (first > 0 && lines.length - first < 64) {
    const line = lines[first - 1];
    if (/[\u0000-\u001f\u007f-\u009f]/.test(line)) break;
    const size = encoder.encode(line).length + 2;
    if (bytes + size > RECENT_HISTORY_BYTES) break;
    bytes += size;
    first -= 1;
  }
  return lines.slice(first);
}

function sameGeometry(left: TerminalSize, right: TerminalSize): boolean {
  return left.columns === right.columns && left.rows === right.rows;
}

export class TerminalPresenter {
  hasContent(): boolean { return this.has_content; }
  copyLines(): Promise<string[]> { return this.operationTail.then(() => this.adapter.copyLines?.() ?? []); }
  historyBytes(): number | null { return this.adapter.historyBytes?.() ?? null; }
  cellDimensions() { return this.adapter.cellDimensions?.() ?? null; }
  refresh(): void { this.adapter.refresh?.(); }
  private adapter: TerminalAdapter;
  private operationTail = Promise.resolve();
  private disposed = false;
  private has_content = false;
  private generation = 0;
  private terminalSize: TerminalSize;
  private sequence: bigint | null = null;
  private checkpointSequence: bigint | null = null;
  private historyBase: HistoryBase | null = null;
  private historyGeneration: string | undefined;
  // True only while every row after the last verified projection has
  // arrived through contiguous advances on the same grid and timeline.
  private alignedHistory = false;
  private replay = new Uint8Array();
  private replayBytes = 0;
  private stage: HistoryStage | null = null;
  private inlineHistory: Promise<boolean> | null = null;
  private previewPosition: PreviewPosition | null = null;

  constructor(private readonly factory: TerminalAdapterFactory, initialSize: TerminalSize) {
    this.terminalSize = initialSize;
    this.adapter = factory(initialSize);
  }

  write(data: Uint8Array, sequence_end?: string, sequence_start?: string, kind?: AdvanceEvent["kind"]): Promise<void> {
    return this.enqueue(async () => {
      const preview = this.previewPosition;
      // Reject broken ranges before the parser can change its screen or emit a reply.
      if (kind !== undefined && sequence_start !== undefined && sequence_end !== undefined) {
        const start = BigInt(sequence_start);
        const range = BigInt(sequence_end) - start;
        if ((this.sequence !== null && start !== this.sequence) ||
          (kind === "repaint" ? !data.length || range <= BigInt(data.length) : range !== BigInt(data.length))) {
          this.cancelHistory();
          throw new Error("Invalid terminal advance range");
        }
      }
      await this.writeBytes(this.adapter, data, true);
      if (data.length) this.has_content = true;
      this.recordReplay(data, sequence_end, sequence_start);
      // With no preview rows xterm initially follows the live edge. Pin the
      // first available row once, so a later jump to latest takes precedence.
      if (preview?.awaiting_rows && preview === this.previewPosition) {
        const depth = this.adapter.scrollbackDepth?.();
        if (depth == null) this.previewPosition = null;
        else if (depth > 0) {
          preview.awaiting_rows = false;
          if (!this.adapter.viewportOffset?.()) this.adapter.activate?.(depth);
        }
      }
    });
  }

  restoreCheckpoint(
    terminalSize: TerminalSize,
    historyLines: string[],
    payload: Uint8Array,
    inputPrefix: Uint8Array,
    sequence = "0",
    snapshot_id: string | null = null,
    coverage?: HistoryCoverage,
    review_distance?: number,
  ): Promise<void> {
    const previous = this.previewPosition;
    const pending_preview = this.stage?.preview_rows;
    this.cancelHistory();
    const generation = this.generation;
    // A replacement may queue before this preview finishes writing. Pass
    // the position forward with the ordered checkpoint, never its stage.
    const preview = { clipped_rows: 0, awaiting_rows: false };
    this.previewPosition = preview;
    return this.enqueue(async () => {
      const next = BigInt(sequence);
      const replaced = coverage && (
        (this.historyGeneration !== undefined && this.historyGeneration !== coverage.generation) ||
        coverage.total_rows === "0" || (this.sequence !== null && next < this.sequence)
      );
      const matches = snapshot_id !== null && coverage?.generation !== undefined &&
        !replaced && this.historyGeneration === coverage.generation && this.sequence !== null;
      this.alignedHistory &&= matches && next === this.sequence && sameGeometry(terminalSize, this.terminalSize);
      const deferred = coverage && "deferred_rows" in coverage ? Number(coverage.deferred_rows) : 0;
      const retain = matches && (this.adapter.scrollbackDepth?.() ?? 0) > 0;
      const viewport_offset = replaced ? 0 : this.alignedHistory && review_distance !== undefined
        ? review_distance : this.viewportOffset(previous);
      // With a bottom-aligned cursor xterm moves lines between the grid and
      // scrollback on resize. This grid is about to be replaced. Cancel any
      // partial escape and home outside origin mode before changing its height.
      if (retain && this.terminalSize.rows !== terminalSize.rows) {
        await this.writeBytes(this.adapter, homeBeforeResize);
      }
      this.terminalSize = terminalSize;
      this.adapter.resize(terminalSize.columns, terminalSize.rows);
      this.sequence = next;
      this.historyGeneration = coverage?.generation;
      this.checkpointSequence = this.sequence;
      // Keep the decoded base exactly once until its verified rows are installed.
      this.historyBase = snapshot_id !== null && generation === this.generation ? {
        snapshot_id, sequence, terminal_size: terminalSize, payload, input_prefix: inputPrefix,
        empty: coverage?.total_rows === "0" && historyLines.length === 0,
        anchor: this.alignedHistory ? this.adapter.anchorHistory?.(Number(coverage?.total_rows), deferred) : undefined,
        scrollback_limit: coverage && "scrollback_limit" in coverage && coverage.scrollback_limit !== undefined
          ? coverage.scrollback_limit : String(MAX_HISTORY_ROWS),
      } : null;
      // An incremental checkpoint can omit every preview row. Keep the actual
      // scrollback until the verified replacement catches up. Appending its
      // recent tail here would duplicate rows already visible to the user.
      const recent = retain ? [] : recentHistory(historyLines);
      const inline = snapshot_id === null && recent.length < historyLines.length;
      const chunks: Uint8Array[] = [retain ? resetScreen(terminalSize.columns) : reset];
      if (recent.length) {
        chunks.push(encoder.encode(`${recent.map(literalRow).join("\r\n")}\r\n${"\r\n".repeat(Math.max(0, terminalSize.rows - 1))}`));
      }
      chunks.push(home, payload, inputPrefix);
      await this.writeBytes(this.adapter, concatenate(chunks));
      this.has_content = true;
      if (viewport_offset > 0 && this.previewPosition !== null) {
        if (this.adapter.viewportOffset?.() !== viewport_offset) this.adapter.activate?.(viewport_offset);
        const depth = this.adapter.scrollbackDepth?.();
        if (depth != null && viewport_offset > depth && (snapshot_id !== null || inline)) {
          preview.clipped_rows = viewport_offset - depth;
          preview.awaiting_rows = depth === 0;
        }
      }
      if (generation !== this.generation) return;
      // A fast open can beat disk hydration, even before a long last line
      // fits the preview. Stage those saved rows against the live screen.
      const rows = inline
        ? historyLines.slice(-MAX_HISTORY_ROWS).map((text) => ({ text, wrapped: false }))
        : matches ? pending_preview : undefined;
      if (rows) {
        const disk_preview = snapshot_id !== null || (coverage && "preview_terminal_id" in coverage);
        this.inlineHistory = this.startHistory({
          terminal_size: terminalSize, rows, payload, input_prefix: inputPrefix, sequence,
          snapshot_id: "", scrollback_limit: String(MAX_HISTORY_ROWS),
        }, { preview: disk_preview }).catch(() => false);
      }
    });
  }

  /** The latest inline checkpoint's background result, even if it settled before acknowledgement. */
  pendingHistory(): Promise<boolean> | null {
    return this.inlineHistory;
  }

  /** A disk read may finish after a reconnect, resize or newer output.
   * Build against the displayed checkpoint only and leave its cursor alone. */
  expandCache(
    snapshot: Omit<HistoryPresentation, "snapshot_id" | "scrollback_limit">,
    generation: string | undefined,
    current: () => boolean,
  ): Promise<boolean> {
    if (this.disposed || this.historyBase || this.stage || this.historyGeneration !== generation ||
      this.sequence !== BigInt(snapshot.sequence) || !sameGeometry(snapshot.terminal_size, this.terminalSize) ||
      this.adapter.scrollbackDepth?.() == null) return Promise.resolve(false);
    this.checkpointSequence = this.sequence;
    return this.startHistory({ ...snapshot, snapshot_id: "", scrollback_limit: String(MAX_HISTORY_ROWS) }, { valid: current });
  }

  async syncHistory({ snapshot_id, rows, find_prefix }: HistoryReady, verified?: () => void): Promise<boolean> {
    const base = this.historyBase;
    if (!base || base.snapshot_id !== snapshot_id) return false;
    // This checkpoint deliberately leaves a prefix outside the live
    // buffer. Rebuild just its suffix and mark the exact join before replay.
    if (find_prefix) return this.startHistory({ ...base, rows }, { verified });
    const anchor = base.anchor;
    if (!anchor && !base.empty) return this.startHistory({ ...base, rows });
    let result: boolean | Promise<boolean> = false;
    // Observe a stable buffer after any in-flight write. A match already
    // includes all advances and their parser state. Never replay them twice.
    await this.enqueue(() => {
      if (this.historyBase !== base || this.stage) return;
      let matches;
      try {
        matches = base.empty ? !rows.length : anchor?.matches(rows, Number(base.scrollback_limit));
      } catch {
        // A malformed style must fail just as it would in the staged parser.
        return;
      }
      if (matches) {
        this.alignedHistory = true;
        this.previewPosition = null;
        this.releaseBase();
        result = true;
        return;
      }
      const prefix = anchor?.prefix();
      // A rebuild publishes through a later barrier, so do not await it here.
      result = this.startHistory({ ...base, rows: prefix?.length ? [...prefix, ...rows] : rows });
    });
    return result;
  }

  /** Honor explicit navigation even when the preview has no rows to scroll. */
  discardPreviewPosition(): void {
    this.previewPosition = null;
  }

  invalidateLiveHistory(): void {
    this.alignedHistory = false;
    this.cancelLiveHistory();
  }

  cancelLiveHistory(): void {
    // A failed open cannot invalidate a disk-only preview. Replacing the
    // checkpoint or disposing its pane still cancels all pending writes.
    if (this.stage?.preview_rows && this.historyBase === null) return;
    this.cancelHistory();
  }

  cancelHistory(): void {
    this.generation += 1;
    if (this.stage) this.stage.cancelled = true;
    this.stage = null;
    this.inlineHistory = null;
    this.previewPosition = null;
    if (this.historyBase) this.alignedHistory = false;
    this.releaseBase();
    this.checkpointSequence = this.sequence;
  }

  private releaseBase(): void {
    this.historyBase?.anchor?.dispose();
    this.historyBase = null;
    this.replay = new Uint8Array();
    this.replayBytes = 0;
  }

  recreate(terminalSize: TerminalSize): Promise<void> {
    this.cancelHistory();
    return this.enqueue(() => {
      this.adapter.dispose();
      this.terminalSize = terminalSize;
      this.adapter = this.factory(terminalSize);
      this.has_content = false;
      this.sequence = null;
      this.checkpointSequence = null;
      this.historyGeneration = undefined;
      this.alignedHistory = false;
    });
  }

  resize(terminalSize: TerminalSize): Promise<void> {
    this.cancelHistory();
    return this.enqueue(() => {
      this.alignedHistory = false;
      this.terminalSize = terminalSize;
      this.adapter.resize(terminalSize.columns, terminalSize.rows);
    });
  }

  proposeDimensions(): ProposedDimensions | null { return this.adapter.proposeDimensions?.() ?? null; }
  focus(): void { this.adapter.focus?.(); }

  dispose(): void {
    if (this.disposed) return;
    this.cancelHistory();
    this.disposed = true;
    // Let each parser finish its current write before disposing it, or its
    // callback may never run. Cancelled stages dispose themselves afterwards.
    void this.operationTail.then(() => this.adapter.dispose());
  }

  private enqueue(operation: () => void | Promise<void>): Promise<void> {
    const result = this.operationTail.then(() => {
      if (!this.disposed) return operation();
    });
    this.operationTail = result.catch(() => undefined);
    return result;
  }

  private writeBytes(adapter: TerminalAdapter, data: Uint8Array, live_output?: boolean): Promise<void> {
    return data.length ? new Promise((resolve) => adapter.write(data, resolve, live_output)) : Promise.resolve();
  }

  private recordReplay(data: Uint8Array, sequence_end?: string, sequence_start?: string): void {
    if (sequence_end === undefined) {
      this.cancelHistory();
      this.sequence = null;
      this.alignedHistory = false;
      return;
    }
    const end = BigInt(sequence_end);
    const start = sequence_start === undefined ? end - BigInt(data.length) : BigInt(sequence_start);
    if (start !== this.sequence) {
      this.cancelHistory();
      this.historyGeneration = undefined;
      this.alignedHistory = false;
      this.sequence = end;
      this.checkpointSequence = end;
      return;
    }
    this.sequence = end;
    if (!data.length || (this.historyBase === null && !this.stage)) return;
    // Replay always starts at the matching checkpoint. Append complete VT
    // writes, including deltas, without treating raw sequence numbers as
    // byte offsets. Many tiny repaints cost only their bytes.
    const length = this.replayBytes + data.length;
    if (length > MAX_REPLAY_BYTES) {
      this.cancelHistory();
      return;
    }
    if (length > this.replay.length) {
      const capacity = Math.max(length, 1024, this.replay.length * 2);
      const next = new Uint8Array(Math.min(capacity, MAX_REPLAY_BYTES));
      next.set(this.replay);
      this.replay = next;
    }
    this.replay.set(data, this.replayBytes);
    this.replayBytes = length;
  }

  private currentStage(stage: HistoryStage): boolean {
    return !this.disposed && !stage.cancelled && this.stage === stage && stage.generation === this.generation &&
      (!stage.valid || stage.valid());
  }

  private viewportOffset(preview: PreviewPosition | null): number {
    const offset = this.adapter.viewportOffset?.() ?? 0;
    if (!preview?.clipped_rows) return offset;
    const depth = this.adapter.scrollbackDepth?.();
    // A clipped preview stays at the top, or follows the live edge until
    // its first rows are pinned. Movement away from that edge wins.
    if (depth == null || offset !== (preview.awaiting_rows ? 0 : depth)) return offset;
    return depth + preview.clipped_rows;
  }

  private async startHistory(
    snapshot: HistoryPresentation,
    { preview = false, valid, verified }: { preview?: boolean; valid?: () => boolean; verified?: () => void } = {},
  ): Promise<boolean> {
    const sequence = BigInt(snapshot.sequence);
    if (this.disposed || sequence !== this.checkpointSequence ||
      !sameGeometry(snapshot.terminal_size, this.terminalSize)) return false;
    const requested_limit = Number(snapshot.scrollback_limit);
    if (!Number.isSafeInteger(requested_limit) || requested_limit < 0) return false;
    if (this.stage) this.stage.cancelled = true;
    const scrollback_limit = Math.min(MAX_HISTORY_ROWS, requested_limit);
    const options = { background: true, scrollback_limit };
    const stage: HistoryStage = {
      adapter: this.factory(snapshot.terminal_size, options), generation: this.generation, cancelled: false, valid,
      preview_rows: preview ? snapshot.rows : undefined,
    };
    this.stage = stage;
    let committed = false;
    let join: HistoryAnchor | undefined;
    try {
      // Inspect the primary grid even if this checkpoint displays an alternate
      // screen. Its first row may complete a wrapped prefix from history.
      await this.writeStage(stage, snapshot.payload);
      const primary = stage.adapter.copyPrimaryRows?.();
      if (!primary || primary.length !== snapshot.terminal_size.rows) return false;
      stage.adapter.dispose();
      stage.adapter = this.factory(snapshot.terminal_size, options);
      const rows = [...(scrollback_limit ? snapshot.rows.slice(-scrollback_limit) : []), ...primary];
      let batch = "";
      let deadline = performance.now() + HISTORY_FORMAT_MS;
      for (let index = 0; index < rows.length; index += 1) {
        // xterm can parse saved lines without a display. Open it before the
        // final grid write so the viewport has settled when we restore review.
        if (index === rows.length - primary.length) stage.adapter.prepareDisplay?.();
        const row = rows[index];
        batch += historyRowAnsi(row) + (index + 1 < rows.length && !row.wrapped ? "\r\n" : "");
        if (batch.length >= HISTORY_BATCH_CHARS || index + 1 === rows.length ||
          (index % 32 === 31 && performance.now() >= deadline)) {
          await this.writeStage(stage, encoder.encode(batch));
          batch = "";
          deadline = performance.now() + HISTORY_FORMAT_MS;
        }
      }
      await this.writeStage(stage, home);
      await this.writeStage(stage, snapshot.payload);
      await this.writeStage(stage, snapshot.input_prefix);
      if (verified) join = stage.adapter.anchorHistory?.(snapshot.rows.length, 0);
      let replayed = 0;
      while (this.currentStage(stage)) {
        // Snapshot the end before yielding. Live writes only extend the
        // buffer, so bytes appended during catch-up belong to the next pass.
        const end = this.replayBytes;
        if (end > replayed) {
          await this.writeStage(stage, this.replay.subarray(replayed, end));
          replayed = end;
        }
        // Only the ordered live-write barrier can publish a caught-up model.
        await this.enqueue(() => {
          if (!this.currentStage(stage) || replayed !== this.replayBytes) return;
          if (verified && join?.matches(snapshot.rows, scrollback_limit)) verified();
          const previous = this.adapter;
          const offset = this.viewportOffset(this.previewPosition);
          try {
            stage.adapter.activate?.(offset, this.alignedHistory);
          } catch (error) {
            previous.activate?.(previous.viewportOffset?.());
            throw error;
          }
          this.adapter = stage.adapter;
          this.alignedHistory = !preview && snapshot.snapshot_id !== "";
          this.previewPosition = null;
          this.stage = null;
          // A preview staged after attach still owes the live snapshot
          // every byte received since its checkpoint.
          if (!preview || this.historyBase === null) this.releaseBase();
          committed = true;
          previous.dispose();
        });
        if (committed) return true;
      }
      return false;
    } catch {
      // History is optional: a discarded stage must not interrupt the live
      // parser, acknowledgements, or input.
      return false;
    } finally {
      join?.dispose();
      if (!committed) stage.adapter.dispose();
      if (this.stage === stage) {
        this.stage = null;
        if (this.historyBase === null) this.releaseBase();
      }
    }
  }

  private async writeStage(stage: HistoryStage, data: Uint8Array): Promise<void> {
    for (let offset = 0; offset < data.length; offset += HISTORY_BATCH_BYTES) {
      if (!this.currentStage(stage)) throw new Error("History stage cancelled");
      // xterm schedules each write asynchronously, yielding between batches.
      await this.writeBytes(stage.adapter, data.subarray(offset, offset + HISTORY_BATCH_BYTES));
    }
    if (!this.currentStage(stage)) throw new Error("History stage cancelled");
  }
}
