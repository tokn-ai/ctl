import type { ProgramState } from "../../../lib/types";
import { programActivity, sameStatus } from "../programStatus";
import type { ActivityExtension, AttentionReason, ExtensionContext, ProgramReport, TabActivity, UnreadPolicy } from "./api";

/** The context belongs to one activation. A new foreground process always
 * starts with a new context, even if the previous one used the same signals. */
export class PaneIndicators implements ExtensionContext {
  private readonly identity;
  activity: TabActivity | null = null;
  programStatus?: ProgramReport;
  nativeState?: ProgramState;
  policy: UnreadPolicy = "output";
  released = false;
  completed = false;

  constructor(app: ActivityExtension) {
    this.identity = { extension_id: app.id, name: app.name };
  }

  setUnreadPolicy(policy: UnreadPolicy) {
    this.policy = policy;
  }

  reportStatus(report: ProgramReport) {
    const progress = "progress" in report ? report.progress : undefined;
    if (progress != null && (!Number.isInteger(progress) || progress < 0 || progress > 100)) return;
    const fits = (s: string | undefined, max: number) =>
      s === undefined || (s.length <= max && !/\p{Cc}/u.test(s) && new TextEncoder().encode(s).length <= max);
    if (!fits(report.title, 192) || !fits(report.message, 2048) || sameStatus(this.programStatus, report)) return;
    if ((report.state === "done" || report.state === "error") && this.programStatus?.state !== report.state) {
      this.completed = true;
    }
    this.programStatus = { ...report };
    this.activity = programActivity(this.identity, report);
  }

  setRunning(running: boolean) {
    this.programStatus = undefined;
    if (!running) return this.clear();
    if (this.activity?.kind !== "running") this.activity = { ...this.identity, kind: "running" };
  }

  setAttention(reason: AttentionReason) {
    this.programStatus = undefined;
    if (this.activity?.kind !== "attention" || this.activity.reason !== reason) {
      this.activity = { ...this.identity, kind: "attention", reason };
    }
  }

  setProgress(fraction: number | null) {
    if (fraction !== null && (!Number.isFinite(fraction) || fraction < 0 || fraction > 1)) return;
    this.programStatus = undefined;
    const percent = fraction === null ? null : Math.round(fraction * 100);
    if (this.activity?.kind !== "progress" || this.activity.percent !== percent) {
      this.activity = { ...this.identity, kind: "progress", percent };
    }
  }

  setMetric(metric: string, percent: number) {
    if (!Number.isFinite(percent) || percent < 0 || percent > 100) return;
    this.programStatus = undefined;
    const previous = this.activity;
    const samples = previous?.kind === "metric" && previous.metric === metric ? previous.samples.slice(-15) : [];
    this.activity = { ...this.identity, kind: "metric", metric, samples: [...samples, percent] };
  }

  clear() {
    this.programStatus = undefined;
    this.activity = null;
  }

  complete() {
    this.clear();
    this.completed = true;
  }

  release() {
    this.released = true;
  }
}
