import type { ShellStateSummary } from "../../lib/types";
import type { ActivitySource } from "./activityReader";
import { extensions } from "./extensions";
import type { ActivityManifest, TabActivity, UnreadPolicy } from "./extensions/api";
import type { Signals, WorkerResult } from "./extensions/messages";
import { activityWorkers, type ActivityWorkerPool, type WorkerPort } from "./extensions/workerPool";
import { foregroundExtension } from "./foregroundExtension";
import type { PaneUpdate } from "./TabActivityContext";

interface Frame {
  source?: ActivitySource;
  signals?: Signals;
  candidate?: ActivityManifest;
  live: boolean;
}

interface Activation {
  app: ActivityManifest;
  port: WorkerPort;
  skip_screen: boolean;
  policy?: UnreadPolicy;
}

const max_frames = 32;

function subscribed(app: ActivityManifest, frame?: Signals): Signals | undefined {
  if (!frame) return;
  const title = app.title ? frame.title : undefined;
  const osc = frame.osc?.filter(([code]) => app.osc?.includes(code));
  if (title !== undefined || osc?.length) return { title, osc };
}

/** The renderer never waits for an indicator. One pane owns one port and
 * serializes its signal transitions independently of other panes. */
export class PaneActivity {
  private readonly pane = Symbol("pane");
  private shell: ShellStateSummary | null = null;
  private foreground: ActivityManifest | null = null;
  private active?: Activation;
  private probe?: Activation;
  private activity: TabActivity | null = null;
  private readonly queue: Frame[] = [];
  private pending?: Frame;
  private next_sample = 0;
  private timer?: ReturnType<typeof setTimeout>;
  private suspended = false;

  constructor(
    private readonly publish: (update: PaneUpdate) => void,
    private readonly registered: readonly ActivityManifest[] = extensions,
    private readonly workers: ActivityWorkerPool = activityWorkers,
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
    this.suspended = false;
    this.queue.length = 0;
    this.deactivate();
  }

  private deactivate() {
    this.cancelSample();
    const previous = this.active;
    this.active = undefined;
    this.pending = undefined;
    previous?.port.close();
    this.probe?.port.close();
    this.probe = undefined;
    this.update(null);
  }

  private fallback(live: boolean) {
    this.queue.length = 0;
    this.deactivate();
    if (live) this.update(null, true);
  }

  private open(app: ActivityManifest): Activation | undefined {
    const port = this.workers.open(app.id, () => {
      if (this.probe?.port === port) {
        this.probe = undefined;
        const frame = this.pending;
        this.pending = undefined;
        if (frame) this.dispatch({ ...frame, candidate: undefined });
        this.drain();
        return;
      }
      if (this.active?.port !== port) return;
      // Drop stale state across restarts. The next write can start a fresh
      // worker, unless the pool disabled this extension for repeated failures.
      this.fallback(!!this.pending?.live || this.queue.some((frame) => frame.live));
    });
    if (port) return { app, port, skip_screen: false };
  }

  private activate(app: ActivityManifest) {
    this.active = this.open(app);
    // Process metadata can lag a repaint. Retract only this pane's dot.
    if (this.active) this.update(null, false);
  }

  private setShell(shell: ShellStateSummary | null) {
    if (this.shell === shell) return;
    this.shell = shell;
    const app = foregroundExtension(shell, this.registered);
    if (app !== this.foreground) this.suspended = false;
    this.foreground = app;
    if (this.active?.app === app) return;
    if (app && this.probe?.app === app) {
      // Metadata caught up while the worker was checking its first signal.
      this.active?.port.close();
      this.active = this.probe;
      this.probe = undefined;
      this.update(null, false);
      return;
    }
    this.queue.length = 0;
    this.deactivate();
    if (app && !this.suspended) this.activate(app);
  }

  syncShell(shell: ShellStateSummary | null, source: ActivitySource | undefined) {
    const previous = this.active;
    this.setShell(shell);
    if (this.active && this.active !== previous) this.enqueue({ source, live: false });
  }

  observe(shell: ShellStateSummary | null, source: ActivitySource | undefined, live: boolean) {
    const hints = source?.takeHints();
    this.setShell(shell);
    if (!hints || this.suspended) return this.enqueue({ source, live });

    const candidate = hints.osc && this.registered.find((app) =>
      app.activation_osc !== undefined && hints.osc?.some(([code]) => code === app.activation_osc));
    const target = candidate ?? this.probe?.app ?? this.active?.app ?? this.foreground;
    if (target?.osc?.some((code) => hints.overflow?.has(code))) return this.fallback(live);
    // During a probe keep the foreground subscriptions as well. A malformed
    // candidate must not eat a progress update from the current program.
    const relevant = candidate || this.probe || (target && subscribed(target, hints));
    this.enqueue({ source, signals: relevant ? hints : undefined, candidate, live });
  }

  private enqueue(frame: Frame) {
    if (!this.pending) return this.dispatch(frame);
    // Retain a single redraw between ordered signal writes. Neither a slow
    // worker nor a busy pane can queue unbounded copies of the terminal.
    const last = this.queue[this.queue.length - 1];
    if (last && !last.signals && !frame.signals && last.live === frame.live) {
      this.queue[this.queue.length - 1] = frame;
    } else if (this.queue.length < max_frames) {
      this.queue.push(frame);
    } else {
      this.suspended = true;
      this.fallback(frame.live || this.pending.live || this.queue.some((item) => item.live));
    }
  }

  private dispatch(frame: Frame) {
    // A self-identifying signal can precede the OS foreground transition.
    // Keep the current indicator until the candidate worker confirms a match.
    if (frame.candidate && frame.candidate !== this.active?.app) this.probe = this.open(frame.candidate);
    if (!this.probe && !this.active && this.foreground && !this.suspended) this.activate(this.foreground);
    const active = this.probe ?? this.active;
    if (!active) {
      if (frame.live) this.update(null, true);
      return;
    }
    const signals = active === this.probe
      ? { osc: frame.signals?.osc?.filter(([code]) => code === active.app.activation_osc) }
      : subscribed(active.app, frame.signals);
    if (!signals) {
      if (frame.live && active.policy === "output") this.update(this.activity, true);
      if (!active.skip_screen) this.schedule(active, frame);
      return;
    }
    this.pending = frame;
    active.port.send({ kind: "signals", signals, probe: active === this.probe }, (result) => {
      this.receive(active, frame, result, true);
    });
  }

  private schedule(active: Activation, frame: Frame, immediate = false) {
    const { source, live } = frame;
    if (!source || !active.app.screen) return;
    const remaining = this.next_sample - performance.now();
    if (!immediate && live && remaining > 0) {
      this.timer ??= setTimeout(() => {
        this.timer = undefined;
        this.enqueue({ source, live });
      }, remaining);
      return;
    }
    this.cancelSample();
    this.next_sample = performance.now() + active.app.screen.interval_ms;
    this.pending = frame;
    try {
      const lines = source.lines(active.app.screen.region);
      active.port.send({ kind: "screen", lines }, (result) => this.receive(active, frame, result, false));
    } catch {
      this.fallback(live);
    }
  }

  private receive(active: Activation, frame: Frame, result: WorkerResult, signal: boolean) {
    if (this.probe === active) {
      this.probe = undefined;
      if (result.kind !== "update") {
        active.port.close();
        this.pending = undefined;
        if (result.kind === "unmatched") this.dispatch({ ...frame, candidate: undefined });
        this.drain();
        return;
      }
      this.deactivate();
      this.active = active;
      this.update(null, false);
    }
    if (this.active !== active) return;
    this.pending = undefined;
    if (result.kind === "update") {
      const initial = active.policy === undefined;
      active.policy = result.policy;
      active.skip_screen = result.screen === "skip";
      const activity = result.activity === undefined ? this.activity : result.activity;
      const notify = frame.live && (result.policy === "output" && (signal || initial)
        || result.policy === "completion" && result.completed);
      const started = result.activity && result.activity.kind !== "metric";
      this.update(activity, notify ? true : started ? false : undefined);
      if (result.released && active.app !== this.foreground) this.deactivate();
      else if (active.skip_screen) this.cancelSample();
      else if (signal) this.schedule(active, frame, result.screen === "now");
    }
    this.drain();
  }

  private drain() {
    while (!this.pending && this.queue.length) this.dispatch(this.queue.shift()!);
  }
}
