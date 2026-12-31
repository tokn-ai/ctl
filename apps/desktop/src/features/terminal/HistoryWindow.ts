import type { TerminalHistoryManifest } from "../../lib/types";

export type WindowCoverage = Pick<TerminalHistoryManifest, "generation" | "total_rows"> &
  Partial<Pick<TerminalHistoryManifest, "deferred_rows" | "scrollback_limit">>;
export type RequestHistory = (rows: number) => Promise<void>;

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

  get expanding(): boolean { return this.sent > 0; }
  get depth(): number | undefined { return this.selected || undefined; }

  bind(request: RequestHistory): () => void {
    this.request = request;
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

  replace(snapshot: string | null, coverage?: WindowCoverage): void {
    if (!coverage || this.coverage?.generation !== coverage.generation) {
      this.selected = this.sent = this.wanted = 0;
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
    this.flush(loaded);
    return true;
  }

  /** Called only for an upward navigation action, search or select-all. */
  read(loaded: number, top: number, height: number, full = false): boolean {
    const limit = Number(this.coverage?.scrollback_limit);
    if (full && this.pending && this.coverage && !Number(this.coverage.deferred_rows)) return true;
    if (!this.request || !Number(this.coverage?.deferred_rows) || !limit || loaded >= limit ||
      (!full && top > height)) return false;
    const current = Math.max(loaded, Number(this.coverage?.total_rows));
    const depth = full ? limit : Math.min(limit, Math.max(64, current * 4, loaded - top + height));
    this.wanted = Math.max(this.wanted, depth);
    this.flush(loaded);
    return true;
  }

  private flush(loaded: number): void {
    if (this.pending || this.sent || !this.request || !this.wanted) return;
    const depth = this.wanted;
    this.wanted = 0;
    if (!Number(this.coverage?.deferred_rows) || depth <= loaded) return;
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
