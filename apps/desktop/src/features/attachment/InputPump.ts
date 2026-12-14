const DEFAULT_MAX_QUEUED_BYTES = 64 * 1024;
// Matches decode_input in src-tauri/src/dto.rs. Count the complete xterm
// event, including UTF-8 encoding and any bracketed-paste delimiters.
const MAX_INPUT_BYTES = 1024 * 1024;

export class InputPump {
  private readonly queue: Uint8Array[] = [];
  private queuedBytes = 0;
  private largePending = false;
  private draining = false;

  constructor(
    private readonly send: (data: Uint8Array) => Promise<void>,
    private readonly onError: (error: unknown) => void,
    private readonly maxQueuedBytes = DEFAULT_MAX_QUEUED_BYTES,
  ) {}

  push(data: Uint8Array): "accepted" | "too_large" | "busy" {
    if (!data.length) return "accepted";
    if (data.length > MAX_INPUT_BYTES) return "too_large";
    // A large paste takes one slot alongside the normal typing budget.
    // Both share a single FIFO so a paste is never split or interleaved.
    if (data.length > this.maxQueuedBytes) {
      if (this.largePending) return "busy";
      this.largePending = true;
    } else {
      if (this.queuedBytes + data.length > this.maxQueuedBytes) return "busy";
      this.queuedBytes += data.length;
    }
    this.queue.push(data.slice());
    void this.drain();
    return "accepted";
  }

  clear(): void {
    for (const data of this.queue) this.release(data);
    this.queue.length = 0;
  }

  private release(data: Uint8Array) {
    if (data.length > this.maxQueuedBytes) this.largePending = false;
    else this.queuedBytes -= data.length;
  }

  private async drain(): Promise<void> {
    if (this.draining) {
      return;
    }
    this.draining = true;
    try {
      while (this.queue.length > 0) {
        const data = this.queue.shift();
        if (!data) {
          break;
        }
        try {
          await this.send(data);
        } finally {
          this.release(data);
        }
      }
    } catch (error) {
      this.clear();
      this.onError(error);
    } finally {
      this.draining = false;
    }
  }
}
