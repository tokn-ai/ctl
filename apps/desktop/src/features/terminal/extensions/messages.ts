import type { TabActivity, UnreadPolicy } from "./api";

/** Only these bounded projections of xterm events cross the worker boundary. */
export interface Signals {
  title?: string;
  osc?: [number, string][];
}

export type WorkerInput =
  | { kind: "signals"; signals: Signals; probe: boolean }
  | { kind: "screen"; lines: string[] };

export type WorkerRequest = { pane_id: number } & (WorkerInput | { kind: "close" });

export type WorkerResult =
  | { kind: "closed" | "unmatched" | "clear" }
  | {
    kind: "update";
    activity?: TabActivity | null;
    completed: boolean;
    released: boolean;
    policy: UnreadPolicy;
    screen: "skip" | "now" | "sample";
  };
