import type { ShellStateSummary } from "../../lib/types";
import type { ActivityHints, ActivitySource } from "./activityReader";
import { extensions } from "./extensions";
import type { ActivityManifest, ScreenRegion, TabActivity, UnreadPolicy } from "./extensions/api";
import type { Signals, WorkerResult, WorkerUpdate } from "./extensions/messages";
import { activity_retry_ms, activityWorkers, type ActivityWorkerPool, type WorkerPort } from "./extensions/workerPool";
import { foregroundExtension } from "./foregroundExtension";
import type { PaneUpdate } from "./TabActivityContext";

interface Frame {
  source?: ActivitySource;
  hints?: ActivityHints;
  candidate?: ActivityManifest;
  live: boolean;
  flush_at?: number;
}

interface Activation {
  app: ActivityManifest;
  port: WorkerPort;
  skip_screen: boolean;
  policy?: UnreadPolicy;
  last_batchable?: number;
  last_screen?: { lines: string[]; live: boolean };
}

const max_frames = 32;
const max_batch = 16;
const batch_ms = 100;

function overflowed(codes?: Set<number>, probeCode?: number) {
  return !!codes && (probeCode === undefined || codes.has(probeCode));
}

function canWait(frame: Frame) {
  return frame.live && (!frame.hints || frame.flush_at !== undefined);
}

/** The renderer never waits for an indicator. One pane owns one port and
 * serializes its signal transitions independently of other panes. */
export class PaneActivity {
  private readonly pane = Symbol("pane");
  private shell: ShellStateSummary | null = null;
  private foreground: ActivityManifest | null = null;
  private signal_match?: ActivityManifest;
  private active?: Activation;
  private probe?: Activation;
  private activity: TabActivity | null = null;
  private readonly queue: Frame[] = [];
  private pending?: Frame;
  private batch_timer?: ReturnType<typeof setTimeout>;
  private next_sample = 0;
  private timer?: ReturnType<typeof setTimeout>;
  private retry_after = 0;

  constructor(
    private readonly publish: (update: PaneUpdate) => void,
    private readonly registered: readonly ActivityManifest[] = extensions,
    private readonly workers: ActivityWorkerPool = activityWorkers,
    private readonly publishRegion?: (region: ScreenRegion | undefined) => void,
  ) {}

  // A confirmed signal can precede process metadata. Keep the match
  // independently of the worker port so it survives a worker restart.
  private get selected() {
    return this.signal_match ?? this.foreground;
  }

  private setActive(active: Activation | undefined) {
    this.active = active;
    this.publishRegion?.(this.selected?.screen?.region);
  }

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
    this.signal_match = undefined;
    this.retry_after = 0;
    this.queue.length = 0;
    this.deactivate();
  }

  private deactivate() {
    this.cancelSample();
    clearTimeout(this.batch_timer);
    this.batch_timer = undefined;
    const previous = this.active;
    this.setActive(undefined);
    this.pending = undefined;
    previous?.port.close();
    this.probe?.port.close();
    this.probe = undefined;
    this.update(null);
  }

  private fallback(live: boolean) {
    this.queue.length = 0;
    this.deactivate();
    if (live && this.selected?.unread_on_failure !== false) this.update(null, true);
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
      // Drop stale state across restarts. The pool may briefly pause
      // restarts if this worker has failed twice in quick succession.
      this.fallback(!!this.pending?.live || this.queue.some((frame) => frame.live));
    });
    if (port) return { app, port, skip_screen: false };
  }

  private activate(app: ActivityManifest) {
    this.setActive(this.open(app));
    // Process metadata can lag a repaint. Retract only this pane's dot.
    if (this.active) this.update(null, false);
  }

  private setShell(shell: ShellStateSummary | null) {
    if (this.shell === shell) return;
    const previous = this.shell;
    this.shell = shell;
    // An OSC-confirmed application may precede the OS process observation.
    // A new cwd or output sequence alone does not signal a change of program.
    if (previous && shell && previous.foreground_process_name === shell.foreground_process_name
      && previous.running_command === shell.running_command && previous.prompt_phase === shell.prompt_phase
      && previous.shell_type === shell.shell_type) return;
    const app = foregroundExtension(shell, this.registered);
    if (app !== this.selected) this.retry_after = 0;
    this.signal_match = undefined;
    this.foreground = app;
    if (this.active?.app === app) return;
    if (app && this.probe?.app === app) {
      // Metadata caught up while the worker was checking its first signal.
      this.active?.port.close();
      this.setActive(this.probe);
      this.probe = undefined;
      this.update(null, false);
      return;
    }
    this.queue.length = 0;
    this.deactivate();
    if (app && !this.retry_after) this.activate(app);
  }

  syncShell(shell: ShellStateSummary | null, source: ActivitySource | undefined) {
    const previous = this.active;
    this.setShell(shell);
    if (this.active && this.active !== previous) this.enqueue({ source, live: false });
  }

  /** A reveal can overtake a new extension's request for a different
   * region. Sample the now-current renderer without reporting new output. */
  resampleMissingRegion(region: ScreenRegion | null, source: ActivitySource) {
    const requested = this.active?.app.screen?.region;
    if (requested && requested !== region) this.enqueue({ source, live: false });
  }

  observe(shell: ShellStateSummary | null, source: ActivitySource | undefined, live: boolean) {
    const hints = source?.takeHints();
    this.setShell(shell);
    if (this.retry_after && performance.now() >= this.retry_after) this.retry_after = 0;
    if (!hints || this.retry_after) return this.enqueue({ source, live });

    const candidate = this.registered.find((app) =>
      app.activation_osc !== undefined && hints.get(app.id)?.signals.osc?.some(([code]) => code === app.activation_osc));
    const target = candidate ?? this.probe?.app ?? this.selected;
    const probeCode = candidate !== this.active?.app ? candidate?.activation_osc : undefined;
    if (!this.probe && target && overflowed(hints.get(target.id)?.overflow, probeCode)) {
      return this.fallback(live);
    }
    // A probe or pending release may return control to the foreground program.
    const relevant = candidate || this.probe || (target && hints.has(target.id))
      || (this.pending && this.foreground && hints.has(this.foreground.id));
    this.enqueue({ source, hints: relevant ? hints : undefined, candidate, live });
  }

  private enqueue(frame: Frame) {
    if (frame.hints && this.active) {
      const previous = this.active.last_batchable;
      const repeatable = frame.live && !frame.candidate && frame.hints.get(this.active.app.id)?.batchable;
      const now = repeatable ? performance.now() : undefined;
      this.active.last_batchable = now;
      // First and sparse updates go straight through. The deadline starts on
      // arrival even if the preceding batch is still in flight.
      if (now !== undefined && previous !== undefined && now - previous < batch_ms) frame.flush_at = now + batch_ms;
    }
    if (!this.pending && !this.batch_timer && !frame.flush_at) return this.dispatch(frame);
    // Retain a single redraw between ordered signal writes. Neither a slow
    // worker nor a busy pane can queue unbounded copies of the terminal.
    const last = this.queue[this.queue.length - 1];
    if (last && !last.hints && !frame.hints && last.live === frame.live) {
      this.queue[this.queue.length - 1] = frame;
    } else if (this.queue.length < max_frames) {
      this.queue.push(frame);
    } else {
      this.retry_after = performance.now() + activity_retry_ms;
      return this.fallback(frame.live || !!this.pending?.live || this.queue.some((item) => item.live));
    }
    if (this.batch_timer && (this.queue.length >= max_batch || !canWait(frame))) {
      clearTimeout(this.batch_timer);
      this.batch_timer = undefined;
    }
    this.drain();
  }

  private batch(active: Activation, frame: Frame, first: Signals) {
    const writes = [first];
    for (const next of this.queue) {
      if (next.live !== frame.live || (next.candidate && next.candidate !== active.app)) break;
      if (!next.hints) continue;
      const projection = next.hints.get(active.app.id);
      if (!projection || projection.overflow) break;
      writes.push(projection.signals);
      if (writes.length === max_batch) break;
    }
    return writes;
  }

  private dispatch(frame: Frame) {
    // A self-identifying signal can precede the OS foreground transition.
    // Keep the current indicator until the candidate worker confirms a match.
    if (frame.candidate && frame.candidate !== this.active?.app) this.probe = this.open(frame.candidate);
    if (!this.probe && !this.active && this.selected && !this.retry_after) this.activate(this.selected);
    const active = this.probe ?? this.active;
    if (!active) {
      if (frame.live && this.selected?.unread_on_failure !== false) this.update(null, true);
      return;
    }
    const projection = frame.hints?.get(active.app.id);
    if (overflowed(projection?.overflow, active === this.probe ? active.app.activation_osc : undefined)) {
      return this.fallback(frame.live);
    }
    const signals = active === this.probe
      ? { osc: projection?.signals.osc?.filter(([code]) => code === active.app.activation_osc) }
      : projection?.signals;
    if (!signals) {
      if (frame.live && active.policy === "output") this.update(this.activity, true);
      if (!active.skip_screen) this.schedule(active, frame);
      return;
    }
    active.last_screen = undefined;
    this.pending = frame;
    const reply = (result: WorkerResult) => this.receive(active, frame, result, true);
    if (active !== this.probe && this.queue.length && active.skip_screen) {
      const writes = this.batch(active, frame, signals);
      if (writes.length > 1) return active.port.send({ kind: "batch", writes }, reply);
    }
    active.port.send({ kind: "signals", signals, probe: active === this.probe }, reply);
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
    try {
      const lines = source.lines(active.app.screen.region);
      if (!lines) return;
      this.next_sample = performance.now() + active.app.screen.interval_ms;
      if (active.app.screen.changes_only) {
        const last = active.last_screen;
        // Signals always get their requested read. An identical plain repaint
        // afterwards cannot revoke the title that accompanied that read.
        if (!immediate && last && last.live === live && lines.length === last.lines.length
          && lines.every((line, i) => line === last.lines[i])) return;
        active.last_screen = { lines, live };
      }
      this.pending = frame;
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
        // A late clear is silent, but it can share a write with the foreground
        // program's own signals. Deliver those even when the probe was stale.
        const foreground = this.selected;
        if (result.kind === "unmatched" || (result.kind === "clear" && foreground && frame.hints?.has(foreground.id))) {
          this.dispatch({ ...frame, candidate: undefined });
        }
        this.drain();
        return;
      }
      this.signal_match = active.app;
      this.deactivate();
      this.setActive(active);
      this.update(null, false);
    }
    if (this.active !== active) return;
    this.pending = undefined;
    if (result.kind === "update") this.apply(active, frame, result, signal);
    if (result.kind === "batch") {
      // Only consume acknowledged writes. Before the final result the worker
      // guarantees "skip", so intervening plain redraws need no screen read.
      for (const [index, update] of result.updates.entries()) {
        if (this.active !== active) return;
        if (index > 0) {
          let next = this.queue.shift();
          while (next && !next.hints) {
            this.dispatch(next);
            next = this.queue.shift();
          }
          if (!next) return this.fallback(frame.live);
          frame = next;
        }
        this.apply(active, frame, update, true);
      }
    }
    this.drain();
  }

  private apply(active: Activation, frame: Frame, result: WorkerUpdate, signal: boolean) {
    const initial = active.policy === undefined;
    active.policy = result.policy;
    active.skip_screen = result.screen === "skip";
    const activity = result.activity === undefined ? this.activity : result.activity;
    const notify = frame.live && (result.policy === "output" && (signal || initial)
      || result.policy === "completion" && result.completed);
    const started = result.activity && result.activity.kind !== "metric";
    this.update(activity, notify ? true : started ? false : undefined);
    if (result.released) {
      this.signal_match = undefined;
      if (active.app !== this.foreground) return this.deactivate();
    }
    if (active.skip_screen) this.cancelSample();
    else if (signal) this.schedule(active, frame, result.screen === "now");
  }

  private drain() {
    while (!this.pending && !this.batch_timer && this.queue.length) {
      const deadline = this.queue[0].flush_at;
      if (deadline && this.active?.skip_screen && this.activity && this.queue.length < max_batch
        && this.queue.every(canWait)) {
        const remaining = deadline - performance.now();
        if (remaining > 0) {
          this.batch_timer = setTimeout(() => {
            this.batch_timer = undefined;
            this.drain();
          }, remaining);
          return;
        }
      }
      this.dispatch(this.queue.shift()!);
    }
  }
}
