import HighlightWorker from "./highlight.worker?worker&inline";
import type { Highlight, HighlightRequest, HighlightResult } from "./highlight";

// Fences in the same document share the grammar bundle. Release the worker
// when the last request finishes or the preview closes.
const pending = new Map<number, (tokens: Highlight[]) => void>();
let next_id = 0;
let worker: Worker | undefined;
let timeout: number | undefined;

function stop() {
  window.clearTimeout(timeout);
  worker?.terminate();
  worker = undefined;
  pending.clear();
}

function release(id: number) {
  if (pending.delete(id) && !pending.size) stop();
}

export function requestHighlight(language: string, text: string, accept: (tokens: Highlight[]) => void) {
  if (!worker) {
    const active = new HighlightWorker({ name: "ctmux-file-highlight" });
    worker = active;
    active.onmessage = ({ data }: MessageEvent<HighlightResult>) => {
      if (data.tokens.length) pending.get(data.id)?.(data.tokens);
      release(data.id);
    };
    active.onerror = () => { if (worker === active) stop(); };
    timeout = window.setTimeout(stop, 5000);
  }
  const id = next_id++;
  pending.set(id, accept);
  worker.postMessage({ id, language, text } satisfies HighlightRequest);
  return () => release(id);
}
