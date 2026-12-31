import type { TerminalHistoryManifest } from "../../lib/types";

export type WindowCoverage = Pick<TerminalHistoryManifest, "generation" | "total_rows"> &
  Partial<Pick<TerminalHistoryManifest, "deferred_rows" | "scrollback_limit">>;
export type RequestHistory = (rows: number) => Promise<void>;

const MIN_LIVE_ROWS = 256;
export const MAX_HISTORY_ROWS = 10_000;

/** One terminal's reading position can outlive its attachment. Bind requests
 * to the current transport and keep the last user-selected depth on resume. */
export class HistoryWindow {
  private request?: RequestHistory;
  private coverage?: WindowCoverage;
  private pending: string | null = null;
  selectAll = false;
  private sent = 0;
  private wanted = 0;
  private selected = 0;
  private windows = false;
  private rotated = false;

  get expanding(): boolean { return this.sent > 0; }
  get online(): boolean { return !!this.request; }
  get depth(): number | undefined { return this.selected || undefined; }
  get limit(): number {
    const limit = Number(this.coverage?.scrollback_limit);
    return Number.isSafeInteger(limit) && limit >= 0 ? Math.min(MAX_HISTORY_ROWS, limit) : MAX_HISTORY_ROWS;
  }

  reviewedCache(depth: number): void {
    this.selected = Math.max(this.selected, depth);
  }

  bind(request: RequestHistory, windows = false): () => void {
    this.request = request;
    this.windows = windows;
    return () => {
      if (this.request !== request) return;
      this.request = undefined;
      this.selectAll = false;
      // A cursor-only resume cannot deliver an outstanding window. The next
      // open requests it at the deepest depth, including any queued search.
      if (this.wanted) {
        this.selected = this.sent = Math.max(this.selected, this.wanted);
        this.wanted = 0;
      }
    };
  }

  /** Limit automatic growth only if this peer can supply older rows.
   * A selection or a frozen viewport needs room to move with new output. */
  capacity(height: number, reviewing: boolean, live: boolean): number | undefined {
    if (!this.coverage && !this.request) return;
    if (!this.windows || !this.coverage || reviewing || this.selectAll) return this.limit;
    if (this.pending || this.sent) return;
    // Once the reader has returned to live output the next write can
    // release an expanded window. A quiet pane keeps its requested depth.
    if (live) this.selected = 0;
    return Math.min(this.limit, Math.max(MIN_LIVE_ROWS, height * 4, this.selected));
  }

  observe(loaded: number, capacity?: number): void {
    // A new shell can rotate its local ring with no deferred manifest rows.
    // Remember this across a resize that reflows the remaining lines.
    if (this.windows && capacity && capacity < this.limit && loaded >= capacity) {
      this.rotated = true;
    }
  }

  hasOlder(loaded: number): boolean {
    return loaded < this.limit && (this.rotated || !!Number(this.coverage?.deferred_rows));
  }

  replace(snapshot: string | null, coverage?: WindowCoverage): void {
    if (!coverage || this.coverage?.generation !== coverage.generation) {
      this.selected = this.sent = this.wanted = 0;
      this.rotated = false;
      this.selectAll = false;
    }
    this.coverage = coverage;
    this.pending = snapshot;
    // An automatic replacement may have been queued before our request.
    if (!coverage || !Number(coverage.deferred_rows) || Number(coverage.total_rows) >= this.sent) {
      this.sent = 0;
    }
  }

  installed(snapshot: string, loaded: number): boolean {
    if (this.pending !== snapshot) return false;
    this.pending = null;
    this.rotated = false;
    this.flush(loaded);
    return true;
  }

  /** Called only for an upward navigation action, search or select-all. */
  read(loaded: number, top: number, height: number, full = false): boolean {
    const limit = this.limit;
    if (full && this.pending && this.coverage && !this.hasOlder(loaded)) return true;
    if (!this.request || !this.hasOlder(loaded) || (!full && top > height)) return false;
    const current = this.rotated ? loaded : Math.max(loaded, Number(this.coverage?.total_rows));
    const depth = full ? limit : Math.min(limit, Math.max(64, current * 4, loaded - top + height));
    this.wanted = Math.max(this.wanted, depth);
    this.flush(loaded);
    return true;
  }

  private flush(loaded: number): void {
    if (this.pending || this.sent || !this.request || !this.wanted) return;
    const depth = this.wanted;
    this.wanted = 0;
    if (!this.hasOlder(loaded) || depth <= loaded) return;
    const request = this.request;
    this.sent = depth;
    const previous = this.selected;
    this.selected = Math.max(this.selected, depth);
    void request(depth).catch(() => {
      if (this.request === request && this.sent === depth) {
        this.sent = 0;
        this.selected = previous;
        this.selectAll = false;
      }
    });
  }
}
