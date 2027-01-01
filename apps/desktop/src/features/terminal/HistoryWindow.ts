import type { HistoryFindAction, HistoryFindResponse, HistoryReadyEvent, TerminalHistoryManifest } from "../../lib/types";

export type WindowCoverage = Pick<TerminalHistoryManifest, "generation" | "total_rows"> &
  Partial<Pick<TerminalHistoryManifest, "deferred_rows" | "scrollback_limit">>;
export type RequestHistory = (rows: number, find_id?: number) => Promise<void>;
export type ReadHistoryFind = (id: number, action: HistoryFindAction) => Promise<HistoryFindResponse>;
export type FindLease = { id: number; read: ReadHistoryFind; snapshot?: string };
let next_find_id = 0;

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
  private findRequest?: ReadHistoryFind;
  private findLease?: FindLease;
  private wantFind = false;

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

  get finding(): boolean { return !!this.findLease; }

  findFor(snapshot: string): FindLease | undefined {
    return this.findLease?.snapshot === snapshot ? this.findLease : undefined;
  }

  releaseFind(): void {
    if (this.wantFind) this.wanted = 0;
    this.wantFind = false;
    const lease = this.findLease;
    this.findLease = undefined;
    if (lease) void lease.read(lease.id, { kind: "release" }).catch(() => {});
  }

  bind(request: RequestHistory, windows = false, find?: ReadHistoryFind): () => void {
    this.releaseFind();
    this.request = request;
    this.windows = windows;
    this.findRequest = windows ? find : undefined;
    return () => {
      if (this.request !== request) return;
      this.releaseFind();
      this.findRequest = undefined;
      this.request = undefined;
      this.selectAll = false;
      // A Find ID cannot outlive the attachment. The renderer will renew it
      // on bind if the bar is still open, even for a cursor-only resume.
      if (this.sent > this.selected) this.sent = 0;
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
    if (this.findLease?.snapshot && this.coverage) {
      // Keep room for new output. Once this join rotates out, the renderer
      // switches to ordinary history instead of stitching unrelated rows.
      return Math.min(this.limit, Number(this.coverage.total_rows) + MIN_LIVE_ROWS);
    }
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
    if (this.findLease?.snapshot || !coverage) this.releaseFind();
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

  installed(snapshot: string, loaded: number, prefix?: HistoryReadyEvent["find_prefix"]): boolean {
    if (this.pending !== snapshot) return false;
    this.pending = null;
    this.rotated = false;
    if (prefix && this.coverage) {
      // Rust's verified window is larger than the installed xterm suffix.
      // A subsequent ordinary scroll still needs to be able to expand it.
      this.selected = 0;
      this.coverage = {
        ...this.coverage, deferred_rows: String(prefix.rows),
        total_rows: String(Number(this.coverage.total_rows) - prefix.rows),
      };
      if (this.findLease?.id === prefix.id) this.findLease.snapshot = snapshot;
    } else if (!this.sent && this.findLease) {
      this.releaseFind();
    }
    this.flush(loaded);
    return true;
  }

  /** Called only for an upward navigation action, search or select-all. */
  read(loaded: number, top: number, height: number, full = false, find = false): boolean {
    const limit = this.limit;
    if (find && this.findLease) return true;
    if (full && this.pending && this.coverage && !this.hasOlder(loaded)) return true;
    if (!this.request || !this.hasOlder(loaded) || (!full && top > height)) return false;
    const current = this.rotated ? loaded : Math.max(loaded, Number(this.coverage?.total_rows));
    const depth = full ? limit : Math.min(limit, Math.max(64, current * 4, loaded - top + height));
    if (full) this.wantFind = !!this.findRequest && find && loaded <= Math.max(MIN_LIVE_ROWS, height * 4) && !this.selectAll;
    this.wanted = Math.max(this.wanted, depth);
    this.flush(loaded);
    return true;
  }

  private flush(loaded: number): void {
    if (this.pending || this.sent || !this.request || !this.wanted) return;
    const depth = this.wanted;
    this.wanted = 0;
    const find = this.wantFind && this.findRequest;
    this.wantFind = false;
    if (!this.hasOlder(loaded) || depth <= loaded) return;
    const request = this.request;
    this.sent = depth;
    const previous = this.selected;
    if (!find) this.selected = Math.max(this.selected, depth);
    this.releaseFind();
    const lease = find ? { id: ++next_find_id, read: find } : undefined;
    this.findLease = lease;
    void (lease ? request(depth, lease.id) : request(depth)).catch(() => {
      if (this.request === request && this.sent === depth) {
        if (this.findLease === lease) this.releaseFind();
        this.sent = 0;
        this.selected = previous;
        this.selectAll = false;
      }
    });
  }
}
