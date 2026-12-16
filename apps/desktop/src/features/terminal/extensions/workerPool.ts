import type { WorkerInput, WorkerRequest, WorkerResult } from "./messages";
import { createActivityWorker } from "./workerFactory";

// PaneActivity serializes each pane. One outstanding postMessage per worker
// leaves at most one waiting job per open port, including teardown.
const max_panes = 64;
const startup_ms = 2000;
const execution_ms = 500;
const failure_window_ms = 60_000;
export const activity_retry_ms = 5_000;

type Reply = (result: WorkerResult) => void;
interface Job {
  request: WorkerRequest;
  reply?: Reply;
}

export interface WorkerPort {
  send(request: WorkerInput, reply: Reply): void;
  close(): void;
}

/** Shared by panes of a single program. Opening a port does not start a worker
 * until there is a signal or a sampled screen to deliver. */
class ExtensionWorker {
  private worker?: Worker;
  private readonly panes = new Map<number, () => void>();
  private readonly queue: Job[] = [];
  private current?: Job;
  private deadline?: ReturnType<typeof setTimeout>;
  private next_id = 0;
  private last_failure?: number;
  private retry_after = 0;

  constructor(private readonly id: string, private readonly factory: (id: string) => Worker) {}

  open(failed: () => void): WorkerPort | undefined {
    if (this.panes.size >= max_panes || performance.now() < this.retry_after) return;
    const pane_id = ++this.next_id;
    this.panes.set(pane_id, failed);
    let closed = false;
    return {
      send: (request, reply) => {
        if (closed || !this.panes.has(pane_id)) return;
        this.queue.push({ request: { ...request, pane_id }, reply });
        this.pump();
      },
      close: () => {
        if (closed || !this.panes.has(pane_id)) return;
        closed = true;
        // Drop callbacks immediately, including a stale in-flight result.
        if (this.current?.request.pane_id === pane_id) this.current.reply = undefined;
        for (let i = this.queue.length - 1; i >= 0; i--) {
          if (this.queue[i].request.pane_id === pane_id) this.queue.splice(i, 1);
        }
        if (!this.worker) {
          this.panes.delete(pane_id);
          return;
        }
        this.queue.push({ request: { kind: "close", pane_id } });
        this.pump();
      },
    };
  }

  private pump() {
    if (this.current) return;
    const job = this.queue.shift();
    if (!job) return;
    this.current = job;
    try {
      const starting = !this.worker;
      if (!this.worker) {
        const worker = this.worker = this.factory(this.id);
        worker.onerror = worker.onmessageerror = () => {
          if (worker === this.worker) this.fail();
        };
        worker.onmessage = ({ data }: MessageEvent<WorkerResult>) => {
          if (worker !== this.worker || !this.current) return;
          clearTimeout(this.deadline);
          const finished = this.current;
          this.current = undefined;
          if (finished.request.kind === "close") {
            this.panes.delete(finished.request.pane_id);
            if (!this.panes.size) this.stop();
          } else {
            finished.reply?.(data);
          }
          this.pump();
        };
      }
      this.deadline = setTimeout(() => this.fail(), starting ? startup_ms : execution_ms);
      this.worker.postMessage(job.request);
    } catch {
      this.fail();
    }
  }

  private stop() {
    clearTimeout(this.deadline);
    const worker = this.worker;
    this.worker = undefined;
    worker?.terminate();
    this.current = undefined;
    this.queue.length = 0;
  }

  private fail() {
    this.stop();
    const now = performance.now();
    // A backgrounded webview can miss multiple deadlines. Retry on demand
    // after a pause, without polling or disabling every pane until relaunch.
    if (this.last_failure !== undefined && now - this.last_failure < failure_window_ms) {
      this.retry_after = now + activity_retry_ms;
    }
    this.last_failure = now;
    const callbacks = [...this.panes.values()];
    this.panes.clear();
    for (const failed of callbacks) failed();
  }
}

export class ActivityWorkerPool {
  private readonly workers = new Map<string, ExtensionWorker>();

  constructor(private readonly factory: (id: string) => Worker = createActivityWorker) {}

  open(id: string, failed: () => void) {
    let worker = this.workers.get(id);
    if (!worker) {
      worker = new ExtensionWorker(id, this.factory);
      this.workers.set(id, worker);
    }
    return worker.open(failed);
  }
}

export const activityWorkers = new ActivityWorkerPool();
