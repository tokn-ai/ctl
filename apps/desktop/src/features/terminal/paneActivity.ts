import type { ShellStateSummary } from "../../lib/types";
import type { ActivityHints, ActivitySource } from "./activityReader";
import { extensions } from "./extensions";
import type { ActivityExtension, ExtensionHooks } from "./extensions/api";
import { PaneIndicators } from "./extensions/paneIndicators";
import { foregroundExtension } from "./foregroundExtension";
import type { PaneUpdate, TabActivity } from "./TabActivityContext";

type SampleOrigin = "replay" | "output" | "trailing";

interface Activation {
  app: ActivityExtension;
  ctx: PaneIndicators;
  hooks: ExtensionHooks<object>;
}

function matchSignal(frame: ActivityHints, registered: readonly ActivityExtension[]) {
  let clear = false;
  for (const app of registered) {
    const hints = frame.get(app);
    if (!hints || !app.matchSignal) continue;
    try {
      const match = app.matchSignal(hints);
      if (match === "activate") return app;
      if (match === "clear") clear = true;
    } catch {
      // A failing detector must not displace the active extension.
    }
  }
  return clear ? "clear" : undefined;
}

/** One host per attachment. Replay can seed an indicator but never an unread dot. */
export class PaneActivity {
  private readonly pane = Symbol("pane");
  private shell: ShellStateSummary | null = null;
  private foreground: ActivityExtension | null = null;
  private active?: Activation;
  private activity: TabActivity | null = null;
  private next_sample = 0;
  private timer?: ReturnType<typeof setTimeout>;

  constructor(
    private readonly publish: (update: PaneUpdate) => void,
    private readonly registered: readonly ActivityExtension[] = extensions,
  ) {}

  private update(activity: TabActivity | null, unread?: boolean) {
    const changed = this.activity !== activity;
    if (!changed && unread === undefined) return;
    this.activity = activity;
    try {
      this.publish({ pane: this.pane, activity: changed ? activity : undefined, unread });
    } catch {
      // Indicators must never interfere with output acknowledgements.
    }
  }

  private cancelSample() {
    clearTimeout(this.timer);
    this.timer = undefined;
    this.next_sample = 0;
  }

  reset() {
    this.shell = null;
    this.foreground = null;
    this.activate(null);
  }

  private activate(app: ActivityExtension | null) {
    if (app === (this.active?.app ?? null)) return;
    this.cancelSample();
    const previous = this.active;
    this.active = undefined;
    try {
      previous?.hooks.onExit?.();
    } catch {
      // The previous instance has been discarded. Always allow its replacement.
    }
    // Metadata can lag the first repaint. Retract only this pane's marker.
    this.update(null, app ? false : undefined);
    if (app) {
      const ctx = new PaneIndicators(app);
      this.active = { app, ctx, hooks: app.create(ctx) };
    }
  }

  private setShell(shell: ShellStateSummary | null) {
    if (this.shell === shell) return;
    this.shell = shell;
    this.foreground = foregroundExtension(shell, this.registered);
    this.activate(this.foreground);
  }

  syncShell(shell: ShellStateSummary | null, source: ActivitySource | undefined) {
    const previous = this.active;
    try {
      this.setShell(shell);
      if (this.active && this.active !== previous) this.sample(this.active, source, "replay");
    } catch {
      this.activate(null);
    }
  }

  observe(shell: ShellStateSummary | null, source: ActivitySource | undefined, live: boolean) {
    const frame = source?.takeHints();
    try {
      this.setShell(shell);
      const match = frame && matchSignal(frame, this.registered);
      if (match && match !== "clear") this.activate(match);
      const instance = this.active;
      if (!instance) {
        if (live && match !== "clear") this.update(null, true);
        return;
      }
      const { app, hooks } = instance;
      const hints = frame?.get(app);
      const origin = live ? "output" : "replay";
      const action = hooks.onOutput?.(hints);
      if (action === "skip" || !app.screen || !hooks.onScreenChange || !source) {
        this.cancelSample();
      } else {
        // Coalesce redraws, including the last frame of a burst. Never poll a quiet pane.
        const remaining = this.next_sample - performance.now();
        if (!live || action === "now" || remaining <= 0) return this.sample(instance, source, origin, hints);
        this.timer ??= setTimeout(() => this.sample(instance, source, "trailing"), remaining);
      }
      this.flush(instance, origin);
    } catch {
      this.activate(null);
      if (live) this.update(null, true);
    }
  }

  private sample(instance: Activation, source: ActivitySource | undefined, origin: SampleOrigin, hints?: object) {
    this.cancelSample();
    const { app, hooks } = instance;
    try {
      if (source && app.screen && hooks.onScreenChange) {
        this.next_sample = performance.now() + app.screen.interval_ms;
        hooks.onScreenChange(source.lines(app.screen.region), hints);
      }
      this.flush(instance, origin);
    } catch {
      this.activate(null);
      if (origin === "output") this.update(null, true);
    }
  }

  private flush({ ctx }: Activation, origin: SampleOrigin) {
    const { activity, policy } = ctx;
    // A trailing read can discover a completion, but it isn't fresh output.
    const notify = (origin === "output" && policy === "output")
      || (origin !== "replay" && policy === "completion" && ctx.completed);
    ctx.completed = false;
    const started = activity && activity !== this.activity && activity.kind !== "metric";
    this.update(activity, notify ? true : started ? false : undefined);
    if (ctx.released) {
      ctx.released = false;
      this.activate(this.foreground);
    }
  }
}
