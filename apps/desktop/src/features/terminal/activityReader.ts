import type { Terminal } from "@xterm/xterm";
import type { HiddenActivityEvent } from "../../lib/types";
import { extensions } from "./extensions";
import type { ActivityManifest, OscSubscription, ScreenRegion } from "./extensions/api";
import type { Signals } from "./extensions/messages";

interface Projection {
  signals: Signals;
  batchable: boolean;
  overflow?: Set<number>;
}

type Subscription = { id: string } & Exclude<OscSubscription, number>;
export type ActivityHints = Map<string, Projection>;

export interface ActivitySource {
  takeHints(): ActivityHints | undefined;
  lines(region: ScreenRegion): string[] | undefined;
}

/** A delayed worker sample must read the latest pane state, including when
 * the foreground app changes or the renderer catches up in the meantime. */
export class PaneActivitySource implements ActivitySource {
  hidden?: { region: HiddenActivityEvent["region"]; lines: string[] };

  constructor(private readonly renderer: () => ActivitySource | undefined) {}

  sample({ region, lines }: HiddenActivityEvent) {
    const previous = this.hidden?.region === region ? this.hidden.lines : undefined;
    this.hidden = {
      region,
      lines: lines.map((line) => typeof line === "number" ? previous?.[line] ?? "" : line),
    };
  }

  takeHints() {
    return this.hidden ? undefined : this.renderer()?.takeHints();
  }

  lines(region: ScreenRegion) {
    if (!this.hidden) return this.renderer()?.lines(region);
    // A new region may still be in flight. Never sample stale xterm rows.
    return this.hidden.region === region ? this.hidden.lines : undefined;
  }
}

/** xterm assembles split sequences. Only collect bounded data here, never
 * execute a parser supplied by an extension on the rendering thread. */
export class ActivityReader implements ActivitySource {
  private hints?: ActivityHints;
  private readonly counts = new Map<Subscription, number>();
  recording = false;

  constructor(private readonly terminal: Terminal, registered: readonly ActivityManifest[] = extensions) {
    const subscriptions = new Map<number, Subscription[]>();
    for (const app of registered) {
      for (const rule of app.osc ?? []) {
        const sub = typeof rule === "number" ? { id: app.id, code: rule } : { id: app.id, ...rule };
        const list = subscriptions.get(sub.code) ?? [];
        if (list.some((entry) => entry.id === app.id)) continue;
        list.push(sub);
        subscriptions.set(sub.code, list);
      }
    }
    for (const [code, subscribers] of subscriptions) {
      terminal.parser.registerOscHandler(code, (payload) => {
        if (!this.recording || payload.length > 512) return false;
        for (const sub of subscribers) {
          if (sub.prefix && !payload.startsWith(sub.prefix)) continue;
          if (sub.exclude_prefix && payload.startsWith(sub.exclude_prefix)) continue;
          // A flood for another subscriber must not exhaust this one's budget.
          const frame = this.projection(sub.id);
          const count = this.counts.get(sub) ?? 0;
          if (count >= 32) {
            (frame.overflow ??= new Set()).add(code);
            continue;
          }
          this.counts.set(sub, count + 1);
          if (!sub.batch_prefix || !payload.startsWith(sub.batch_prefix)) frame.batchable = false;
          (frame.signals.osc ??= []).push([code, payload]);
        }
        return false;
      });
    }
    const titles = registered.filter((app) => app.title);
    if (titles.length) terminal.onTitleChange((title) => {
      if (!this.recording) return;
      for (const app of titles) {
        const frame = this.projection(app.id);
        frame.signals.title = title.slice(0, 256);
        frame.batchable = false;
      }
    });
  }

  private projection(id: string): Projection {
    const hints = this.hints ??= new Map();
    let frame = hints.get(id);
    if (!frame) {
      frame = { signals: {}, batchable: true };
      hints.set(id, frame);
    }
    return frame;
  }

  takeHints() {
    const hints = this.hints;
    this.hints = undefined;
    if (this.counts.size) this.counts.clear();
    return hints;
  }

  lines(region: ScreenRegion) {
    const buffer = this.terminal.buffer.active;
    const rows = this.terminal.rows;
    // Read the live screen even when the user has scrolled into history.
    const end = region === "header" ? Math.min(rows, 48) :
      region === "cursor" ? Math.min(rows, buffer.cursorY + 1) : Math.min(rows, buffer.cursorY + 4);
    const start = region === "header" ? 0 : Math.max(0, end - (region === "cursor" ? 6 : 12));
    const lines: string[] = [];
    for (let row = start; row < end; row++) {
      lines.push(buffer.getLine(buffer.baseY + row)?.translateToString(true, 0, Math.min(512, this.terminal.cols)).slice(0, 512) ?? "");
    }
    return lines;
  }
}

/** With daemon snapshots, never interpret a replayed OSC 7501 as a fresh
 * worker signal. Other subscriptions on the same write still apply. */
export function consumeProgramStatus(hints: ActivityHints) {
  let found = false;
  for (const [id, frame] of hints) {
    const signals = frame.signals;
    if (!frame.overflow?.delete(7501) && !signals.osc?.some(([code]) => code === 7501)) continue;
    found = true;
    if (!frame.overflow?.size) frame.overflow = undefined;
    signals.osc = signals.osc?.filter(([code]) => code !== 7501);
    if (!signals.osc?.length && signals.title === undefined && !frame.overflow) hints.delete(id);
  }
  return found;
}
