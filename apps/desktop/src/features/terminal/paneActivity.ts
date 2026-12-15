import type { ShellStateSummary } from "../../lib/types";
import type { ActivityHints, ActivitySource } from "./activityReader";
import { cargoProgress, foregroundApp, htopCpu } from "./appSignals";
import { codexActivity, type CodexAttention, type CodexProgramStatus } from "./codexActivity";
import type { PaneUpdate, TabActivity } from "./TabActivityContext";

/** One tracker per attachment. Replay can seed an icon but never an unread dot. */
export class PaneActivity {
  private readonly pane = Symbol("pane");
  private shell: ShellStateSummary | null = null;
  private app: ReturnType<typeof foregroundApp> = null;
  private activity: TabActivity | null = null;
  private cargo_progress_reported = false;
  private codex_status?: CodexProgramStatus;
  private codex_result_seen = false;
  private dialog?: { id: string; reason: CodexAttention };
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
    this.cargo_progress_reported = false;
    this.codex_status = undefined;
    this.codex_result_seen = false;
    this.dialog = undefined;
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
    if (hints?.dialogs || (hints?.codex && hints.codex !== this.queueStatus())) {
      return this.observeCodex(hints, live, source);
    }
    if (!this.app) {
      if (live) this.update(null, true);
      return;
    }

    if (this.app === "cargo" && hints?.progress !== undefined) {
      this.cancelSample();
      this.cargo_progress_reported = true;
      this.cargo(hints.progress, live);
      return;
    }
    if (this.cargo_progress_reported || this.dialog || !source) return;
    if (this.codex_status && !this.queueStatus()) return;

    // Coalesce redraws, including the last frame of a burst. No timer polls
    // a quiet terminal. Inspect only the current application's screen region.
    const remaining = this.next_sample - performance.now();
    const check_title = this.app === "codex" && !this.codex_status && (hints?.title || hints?.notification);
    if (live && remaining > 0 && !check_title) {
      this.timer ??= setTimeout(() => this.sample(source, true), remaining);
      return;
    }
    this.sample(source, live, hints);
  }

  // OSC 7501 can keep reporting work while the user can answer a question.
  // Keep the underlying status to restore it as soon as the queue clears.
  private queueStatus() {
    const status = this.codex_status;
    return status === "working" || status === "other" ? status : undefined;
  }

  private observeCodex({ codex, dialogs, started, completed }: ActivityHints, live: boolean, source?: ActivitySource) {
    // Lifecycle messages identify Codex even before the first process observation.
    if (codex && codex !== "clear") this.changeApp("codex");
    // Startup dialogs can cover a turn. Only the matching clear removes one.
    if (dialogs) for (const [id, status] of dialogs) {
      if (status !== "clear") {
        this.changeApp("codex");
        this.dialog = { id, reason: status };
      } else if (this.dialog?.id === id) {
        this.dialog = undefined;
      }
    }
    if (this.app !== "codex") return;
    this.cancelSample();
    if (codex) this.codex_status = codex;
    if (started || codex === "working") this.codex_result_seen = false;
    const result = completed || codex === "done" || codex === "error";
    const notify = live && result && !this.codex_result_seen;
    if (result) this.codex_result_seen = true;
    if (!this.dialog && source && this.queueStatus()) return this.sample(source, live);
    this.codex(this.dialog?.reason ?? this.codex_status ?? "idle", notify);
    if (!this.dialog && (!this.codex_status || this.codex_status === "clear")) {
      this.changeApp(foregroundApp(this.shell));
    }
  }

  private codex(status: CodexProgramStatus | "unknown", notify: boolean) {
    switch (status) {
      case "unknown":
        return;
      case "working":
        if (this.activity?.kind !== "codex") this.update({ kind: "codex" }, false);
        return;
      case "question": case "approval": case "other":
        if (this.activity?.kind !== "attention" || this.activity.reason !== status) {
          this.update({ kind: "attention", reason: status }, false);
        }
        return;
      default:
        this.update(null, notify ? true : undefined);
    }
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
      const state = codexActivity({
        title: hints?.title ?? null,
        lines: source.lines("footer"),
        notification: !!hints?.notification,
        program_status: this.queueStatus(),
      });
      this.codex(state, live && state === "idle" && this.activity?.kind === "codex");
    }
  }
}
