import type { ActivityExtension, AttentionReason, ExtensionContext, TabActivity, UnreadPolicy } from "./api";

/** The context belongs to one activation. A new foreground process always
 * starts with a new context, even if the previous one used the same signals. */
export class PaneIndicators implements ExtensionContext {
  private readonly identity;
  activity: TabActivity | null = null;
  policy: UnreadPolicy = "output";
  released = false;
  completed = false;

  constructor(app: ActivityExtension) {
    this.identity = { extension_id: app.id, name: app.name };
  }

  setUnreadPolicy(policy: UnreadPolicy) {
    this.policy = policy;
  }

  setRunning(running: boolean) {
    if (!running) return this.clear();
    if (this.activity?.kind !== "running") this.activity = { ...this.identity, kind: "running" };
  }

  setAttention(reason: AttentionReason) {
    if (this.activity?.kind !== "attention" || this.activity.reason !== reason) {
      this.activity = { ...this.identity, kind: "attention", reason };
    }
  }

  setProgress(fraction: number | null) {
    if (fraction !== null && (!Number.isFinite(fraction) || fraction < 0 || fraction > 1)) return;
    const percent = fraction === null ? null : Math.round(fraction * 100);
    if (this.activity?.kind !== "progress" || this.activity.percent !== percent) {
      this.activity = { ...this.identity, kind: "progress", percent };
    }
  }

  setMetric(metric: string, percent: number) {
    if (!Number.isFinite(percent) || percent < 0 || percent > 100) return;
    const previous = this.activity;
    const samples = previous?.kind === "metric" && previous.metric === metric ? previous.samples.slice(-15) : [];
    this.activity = { ...this.identity, kind: "metric", metric, samples: [...samples, percent] };
  }

  clear() {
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
