import type { ActivityExtension } from "./api";
import cargo from "./cargo";
import codex from "./codex";
import htop from "./htop";
import type { WorkerRequest } from "./messages";
import { createWorkerRuntime } from "./workerRuntime";

// jsdom has no dedicated workers. Exercise the real parser and protocol with
// synchronous delivery for deterministic tests of existing terminal behavior.
export function testWorker(app: ActivityExtension) {
  const handle = createWorkerRuntime(app);
  const worker = {
    postMessage(message: WorkerRequest) {
      const data = handle(structuredClone(message));
      worker.onmessage?.({ data: structuredClone(data) } as MessageEvent);
    },
    terminate() {},
  } as Worker;
  return worker;
}

export function createActivityWorker(id: string): Worker {
  const app = [cargo, codex, htop].find((entry) => entry.id === id);
  if (!app) throw new Error("Unknown test extension");
  return testWorker(app);
}
