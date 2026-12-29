import type { ActivityExtension, ExtensionHooks, ProgramReport, TabActivity } from "./api";
import type { Signals, WorkerRequest, WorkerResult, WorkerUpdate } from "./messages";
import { PaneIndicators } from "./paneIndicators";

interface Pane {
  ctx: PaneIndicators;
  hooks: ExtensionHooks<object>;
  previous: ProgramReport | TabActivity | null;
  pending?: object;
}

function report(pane: Pane, screen: WorkerUpdate["screen"]): WorkerUpdate {
  const { activity, programStatus, completed, released, policy } = pane.ctx;
  const update: WorkerUpdate = { kind: "update", policy, screen };
  if (completed) update.completed = true;
  if (released) update.released = true;
  // PaneIndicators preserves object identity when an indicator hasn't changed.
  const current = programStatus ?? activity;
  if (pane.previous !== current) {
    if (programStatus) update.program_status = programStatus;
    else update.activity = activity;
    pane.previous = current;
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

  function summarize({ osc, title }: Signals) {
    const hints = {};
    for (const [code, payload] of osc ?? []) app.onOsc?.(hints, code, payload);
    if (title !== undefined) app.onTitleChange?.(hints, title);
    return hints;
  }

  function output(pane: Pane, hints: object) {
    const action = pane.hooks.onOutput?.(hints);
    const screen = pane.hooks.onScreenChange ? action ?? "sample" : "skip";
    // A delayed read samples the current screen, independent of earlier writes.
    pane.pending = screen === "now" ? hints : undefined;
    return report(pane, screen);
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
      pane.ctx.nativeState = request.native_state;
      pane.hooks.onScreenChange?.(request.lines, hints);
      pane.ctx.nativeState = undefined;
      return report(pane, "sample");
    }

    if (request.kind === "batch") {
      const pane = open(pane_id);
      const updates: WorkerUpdate[] = [];
      for (const write of request.writes) {
        const update = output(pane, summarize(write));
        updates.push(update);
        // The host must service a read or re-route later writes before we continue.
        if (update.screen !== "skip" || update.released) break;
      }
      return { kind: "batch", updates };
    }
    const hints = summarize(request.signals);
    if (request.probe) {
      const match = app.matchSignal?.(hints);
      if (match !== "activate") return { kind: match === "clear" ? "clear" : "unmatched" };
    }
    return output(open(pane_id), hints);
  };
}

export function installWorker(app: ActivityExtension) {
  const handle = createWorkerRuntime(app);
  self.onmessage = ({ data }: MessageEvent<WorkerRequest>) => self.postMessage(handle(data));
}
