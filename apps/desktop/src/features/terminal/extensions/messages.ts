import type { ProgramState } from "../../../lib/types";
import type { ProgramReport, TabActivity, UnreadPolicy } from "./api";

/** Only these bounded projections of xterm events cross the worker boundary. */
export interface Signals {
  title?: string;
  osc?: [number, string][];
}

export type WorkerInput =
  | { kind: "signals"; signals: Signals; probe: boolean }
  | { kind: "batch"; writes: Signals[] }
  | { kind: "screen"; lines: string[]; native_state?: ProgramState };

export type WorkerRequest = { pane_id: number } & (WorkerInput | { kind: "close" });

export interface WorkerUpdate {
  kind: "update";
  activity?: TabActivity | null;
  program_status?: ProgramReport;
  completed?: true;
  released?: true;
  policy: UnreadPolicy;
  screen: "skip" | "now" | "sample";
}

export type WorkerResult =
  | { kind: "closed" | "unmatched" | "clear" }
  | { kind: "batch"; updates: WorkerUpdate[] }
  | WorkerUpdate;
