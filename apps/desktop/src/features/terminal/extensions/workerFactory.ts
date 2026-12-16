import CargoWorker from "./cargo/worker?worker&inline";
import CodexWorker from "./codex/worker?worker&inline";
import HtopWorker from "./htop/worker?worker&inline";

// Each entry imports only its own extension. The packaged webview can start
// these local bundles without fetching a script from the Tauri custom scheme.
const workers = new Map<string, typeof CargoWorker>([
  ["cargo", CargoWorker],
  ["codex", CodexWorker],
  ["htop", HtopWorker],
]);

export function createActivityWorker(id: string): Worker {
  const Entry = workers.get(id);
  if (!Entry) throw new Error("Unknown activity extension");
  return new Entry({ name: "ctmux-activity-" + id });
}
