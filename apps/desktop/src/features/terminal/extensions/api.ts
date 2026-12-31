import type { ActivityRegion, BlockReason, ProgramState } from "../../../lib/types";

export type AttentionReason = "question" | "approval" | "auth" | "other";

/** A single local report owned by the current worker activation. */
export type ProgramReport = { title?: string; message?: string } & (
  | { state: "working"; progress?: number | null }
  | { state: "blocked"; kind?: BlockReason; progress?: number }
  | { state: "idle" | "done" | "error" }
);
export type ScreenRegion = ActivityRegion;
export type UnreadPolicy = "output" | "completion" | "silent";

export type ActivityIdentity = { name: string; detail?: string } & (
  | { source: "osc7501" }
  | { source?: "extension"; extension_id: string }
);

export type TabActivity = ActivityIdentity & (
  | { kind: "attention"; reason: AttentionReason }
  | { kind: "metric"; metric: string; samples: readonly number[] }
  | { kind: "progress"; percent: number | null }
  | { kind: "running" }
);

export interface ExtensionContext {
  readonly activity: TabActivity | null;
  /** State of the daemon report for the current screen sample, when present. */
  readonly nativeState?: ProgramState;
  /** Replace this extension's status. Percentages are integers from 0 to 100. */
  reportStatus(report: ProgramReport): void;
  setUnreadPolicy(policy: UnreadPolicy): void;
  setRunning(running: boolean): void;
  /** Fraction from 0 to 1, or null when the total is unknown. */
  setProgress(fraction: number | null): void;
  setAttention(reason: AttentionReason): void;
  /** Append one percentage to the pane's short sparkline. */
  setMetric(metric: string, percent: number): void;
  clear(): void;
  /** Clear the indicator and report a completed task. Replay is always silent. */
  complete(): void;
  /** End signal-based activation and defer to the current process again. */
  release(): void;
}

export interface ExtensionHooks<Hints> {
  /** Called once per write with subscribed signals. Plain redraws go straight to sampling.
   * Return "skip" to cancel it, or "now" to bypass the sampling interval. */
  onOutput?(hints: Readonly<Hints> | undefined): "skip" | "now" | void;
  onScreenChange?(lines: readonly string[], hints: Readonly<Hints> | undefined): void;
  onExit?(): void;
}

export type OscSubscription = number | {
  readonly code: number;
  readonly prefix?: string;
  readonly exclude_prefix?: string;
  /** Allow a short delivery window for repeated, non-urgent signals. */
  readonly batch_prefix?: string;
};

export interface ActivityManifest {
  readonly id: string;
  readonly name: string;
  readonly match: {
    processes: readonly string[];
    /** Entry points run through a script launcher, such as node or npx. */
    launchers?: readonly string[];
  };
  readonly title?: boolean;
  /** If false, a missing worker or dropped sample cannot produce a generic unread dot. */
  readonly unread_on_failure?: boolean;
  /** Only this self-identifying OSC code can start a worker before a process match. */
  readonly activation_osc?: number;
  readonly osc?: readonly OscSubscription[];
  readonly screen?: { region: ScreenRegion; interval_ms: number; changes_only?: boolean };
}

export interface ActivityExtension<Hints extends object = object> {
  readonly id: string;
  readonly name: string;
  /** Fold signals into an initially empty, private summary for this write.
   * These hooks can run before process metadata arrives. Keep summaries bounded. */
  onOsc?(hints: Partial<Hints>, code: number, payload: string): void;
  onTitleChange?(hints: Partial<Hints>, title: string): void;
  /** Only self-identifying signals should override the foreground match.
   * A late clear is control traffic, even after the application has exited. */
  matchSignal?(hints: Readonly<Partial<Hints>>): "activate" | "clear" | void;
  /** One instance per matched pane. Only this instance receives screen text. */
  create(ctx: ExtensionContext): ExtensionHooks<Partial<Hints>>;
}

export function defineExtension<Hints extends object = object>(extension: ActivityExtension<Hints>): ActivityExtension {
  return extension;
}
