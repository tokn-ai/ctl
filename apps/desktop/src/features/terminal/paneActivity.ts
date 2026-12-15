import type { ShellStateSummary } from "../../lib/types";
import type { ActivityHints, ActivitySource } from "./activityReader";
import { cargoProgress, foregroundApp, htopCpu } from "./appSignals";
import { codexActivity } from "./codexActivity";
import type { PaneUpdate, TabActivity } from "./TabActivityContext";

/** One tracker per attachment. Explicit terminal messages take precedence
 * over sampling. Background replay can seed an icon but never an unread dot. */
export class PaneActivity {
  private readonly pane = Symbol("pane");
  private shell: ShellStateSummary | null = null;
  private app: ReturnType<typeof foregroundApp> = null;
  private activity: TabActivity | null = null;
  private native_progress = false;
  private codex_result_seen = false;
  private next_sample = 0;
  private timer?: ReturnType<typeof setTimeout>;

  constructor(private readonly publish: (update: PaneUpdate) => void) {}

  private update(activity: TabActivity | null, unread?: boolean) {
    if (activity === this.activity && unread === undefined) return;
    const changed = this.activity !== activity;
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
    this.changeApp(null);
  }

  private changeApp(next: ReturnType<typeof foregroundApp>) {
    if (next === this.app) return;
    this.cancelSample();
    this.app = next;
    this.native_progress = false;
    this.codex_result_seen = false;
    // Process metadata can lag the first repaint. Retract only this pane's
    // marker, preserving any unread output from its siblings.
    this.update(null, next ? false : undefined);
  }

  private setShell(shell: ShellStateSummary | null) {
    if (this.shell === shell) return;
    this.shell = shell;
    this.changeApp(foregroundApp(shell));
  }

  syncShell(shell: ShellStateSummary | null, source: ActivitySource | undefined) {
    const previous = this.app;
    this.setShell(shell);
    if (this.app && this.app !== previous && source) this.sample(source, false);
  }

  observe(shell: ShellStateSummary | null, source: ActivitySource | undefined, live: boolean) {
    const hints = source?.takeHints();
    this.setShell(shell);
    // The lifecycle message identifies Codex even before the first process
    // observation, including when it runs through a launcher.
    if (hints?.codex && hints.codex !== "clear") this.changeApp("codex");
    if (!this.app) {
      if (live) this.update(null, true);
      return;
    }

    if (this.app === "codex" && hints?.codex) {
      this.cancelSample();
      this.native_progress = true;
      const { codex, started, completed } = hints;
      if (started || codex === "working") this.codex_result_seen = false;
      const result = completed || codex === "done" || codex === "error";
      const notify = live && result && !this.codex_result_seen;
      if (result) this.codex_result_seen = true;
      if (codex === "working") this.working();
      else this.update(null, notify ? true : undefined);
      if (codex === "clear") this.changeApp(foregroundApp(shell));
      return;
    }
    if (this.app === "cargo" && hints?.progress !== undefined) {
      this.cancelSample();
      this.native_progress = true;
      this.cargo(hints.progress, live);
      return;
    }
    if (this.native_progress || !source) return;

    // Coalesce redraws, including the last frame of a burst. No timer polls
    // a quiet terminal. Inspect only the current application's screen region.
    const remaining = this.next_sample - performance.now();
    if (live && remaining > 0 && !(this.app === "codex" && (hints?.title || hints?.notification))) {
      this.timer ??= setTimeout(() => this.sample(source, true), remaining);
      return;
    }
    this.sample(source, live, hints);
  }

  private working() {
    if (this.activity?.kind !== "codex") this.update({ kind: "codex" }, false);
  }

  private cargo(progress: number | "indeterminate" | "done", live: boolean) {
    if (progress === "done") {
      this.update(null, live && this.activity?.kind === "cargo" ? true : undefined);
      return;
    }
    const percent = progress === "indeterminate" ? null : progress;
    if (this.activity?.kind !== "cargo" || percent !== this.activity.percent) {
      this.update({ kind: "cargo", percent }, false);
    }
  }

  private sample(source: ActivitySource, live: boolean, hints?: ActivityHints) {
    this.cancelSample();
    this.next_sample = performance.now() + (this.app === "htop" ? 1000 : 150);
    if (this.app === "htop") {
      const usage = htopCpu(source.lines("header"));
      const samples = this.activity?.kind === "htop" ? this.activity.samples : [];
      this.update(usage === null ? null : { kind: "htop", samples: [...samples.slice(-15), usage] });
    } else if (this.app === "cargo") {
      const progress = cargoProgress(source.lines("cursor"));
      if (progress !== null) this.cargo(progress, live);
    } else if (this.app === "codex") {
      const state = codexActivity({ title: hints?.title ?? null, lines: source.lines("footer"), notification: !!hints?.notification });
      if (state === "working") this.working();
      if (state === "blocked") this.update(null);
      if (state === "idle" && this.activity) this.update(null, live ? true : undefined);
    }
  }
}
