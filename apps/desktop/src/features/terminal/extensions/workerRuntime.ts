import type { ActivityExtension, ExtensionHooks, TabActivity } from "./api";
import type { WorkerRequest, WorkerResult } from "./messages";
import { PaneIndicators } from "./paneIndicators";

interface Pane {
  ctx: PaneIndicators;
  hooks: ExtensionHooks<object>;
  previous: TabActivity | null;
  pending?: object;
}

type Update = Extract<WorkerResult, { kind: "update" }>;

function report(pane: Pane, screen: Update["screen"]): Update {
  const { activity, completed, released, policy } = pane.ctx;
  const update: Update = { kind: "update", completed, released, policy, screen };
  // PaneIndicators preserves object identity when an indicator hasn't changed.
  if (pane.previous !== activity) {
    update.activity = activity;
    pane.previous = activity;
  }
  pane.ctx.completed = false;
  pane.ctx.released = false;
  return update;
}

/** One worker per extension. Each pane owns its own hooks and indicator state. */
export function createWorkerRuntime(app: ActivityExtension) {
  const panes = new Map<number, Pane>();

  function open(id: number): Pane {
    const existing = panes.get(id);
    if (existing) return existing;
    const ctx = new PaneIndicators(app);
    const pane: Pane = { ctx, hooks: app.create(ctx), previous: null };
    panes.set(id, pane);
    return pane;
  }

  return (request: WorkerRequest): WorkerResult => {
    const { pane_id } = request;
    if (request.kind === "close") {
      const pane = panes.get(pane_id);
      panes.delete(pane_id);
      try {
        pane?.hooks.onExit?.();
      } catch {
        // The pane is gone. A cleanup error must not reset sibling panes.
      }
      return { kind: "closed" };
    }
    if (request.kind === "screen") {
      const pane = open(pane_id);
      const hints = pane.pending;
      pane.pending = undefined;
      pane.hooks.onScreenChange?.(request.lines, hints);
      return report(pane, "sample");
    }

    const hints = {};
    const { osc, title } = request.signals;
    for (const [code, payload] of osc ?? []) app.onOsc?.(hints, code, payload);
    if (title !== undefined) app.onTitleChange?.(hints, title);
    if (request.probe) {
      const match = app.matchSignal?.(hints);
      if (match !== "activate") return { kind: match === "clear" ? "clear" : "unmatched" };
    }
    const pane = open(pane_id);
    const action = pane.hooks.onOutput?.(hints);
    const screen = pane.hooks.onScreenChange ? action ?? "sample" : "skip";
    // A delayed read samples the current screen, independent of earlier writes.
    pane.pending = screen === "now" ? hints : undefined;
    return report(pane, screen);
  };
}

export function installWorker(app: ActivityExtension) {
  const handle = createWorkerRuntime(app);
  self.onmessage = ({ data }: MessageEvent<WorkerRequest>) => self.postMessage(handle(data));
}
