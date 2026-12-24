const RETRY_DELAYS_MS = [0, 1_000, 5_000];
const TIMEOUT_MS = 30_000;

/**
 * One repair budget per incomplete history, including replacement snapshots.
 * A queued request doesn't mean a checkpoint arrived, and live output doesn't
 * indicate progress on the independent scrollback transfer.
 */
export class HistoryRecovery {
  private timer: ReturnType<typeof setTimeout> | null = null;
  private attempts = 0;
  private requesting = false;

  constructor(
    private readonly request: (attachment_id: string) => Promise<void>,
    private readonly exhausted: () => void,
  ) {}

  get incomplete(): boolean {
    return this.timer !== null || this.attempts > 0;
  }

  /** Retire callbacks from the previous phase without replenishing retries. */
  pause(): void {
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
    this.requesting = false;
  }

  reset(): void {
    this.pause();
    this.attempts = 0;
  }

  watch(attachment_id: string, transfer_bytes = 0): void {
    this.pause();
    // The bridge publishes only completed snapshots. Allow slow remote page
    // round trips (older peers use 16 KiB pages) before restarting a download.
    const allowance = 500 * Math.ceil(transfer_bytes / (16 * 1024));
    this.timer = setTimeout(() => this.retry(attachment_id), TIMEOUT_MS + allowance);
  }

  retry(attachment_id: string): void {
    if (this.requesting) return;
    this.pause();
    const delay = RETRY_DELAYS_MS[this.attempts];
    if (delay === undefined) {
      this.exhausted();
      return;
    }
    this.requesting = true;
    const send = () => {
      this.attempts++;
      const retry = () => {
        // A new checkpoint, late success or detach supersedes this request.
        if (this.timer !== deadline) return;
        this.pause();
        this.retry(attachment_id);
      };
      const deadline = setTimeout(retry, TIMEOUT_MS);
      this.timer = deadline;
      void this.request(attachment_id).catch(retry);
    };
    if (delay === 0) send();
    else this.timer = setTimeout(send, delay);
  }
}
