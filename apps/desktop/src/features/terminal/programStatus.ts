import type { ProgramState, ProgramStatus, ProgramStatusRecord } from "../../lib/types";
import type { ActivityIdentity, ActivityManifest, ProgramReport, TabActivity } from "./extensions/api";

// Match ctmux_proto::ProgramStatus::primary. Later updates win ties.
const priority: Record<ProgramState, number> = { blocked: 3, working: 2, done: 1, error: 1, idle: 0 };

function appFor(records: ProgramStatusRecord[], record: ProgramStatusRecord) {
  if (record.app) return record.app;
  let id = record.id;
  while (id !== undefined) {
    const slash = id.lastIndexOf("/");
    id = slash < 0 ? undefined : id.slice(0, slash);
    const app = records.find((r) => r.id === id)?.app;
    if (app) return app;
  }
}

export function primaryStatus(status: ProgramStatus | undefined) {
  if (!status?.records.length) return;
  const record = status.records.reduce((a, b) => priority[a.state] > priority[b.state] ? a : b);
  return { ...record, app: appFor(status.records, record) };
}

type Status = Omit<ProgramStatusRecord, "progress"> & { progress?: number | null };

export function sameStatus(a?: Status, b?: Status) {
  if (!a || !b) return a === b;
  return a.state === b.state && a.title === b.title && a.message === b.message
    && a.kind === b.kind && a.progress === b.progress && a.app === b.app && a.id === b.id;
}

export function matchesProgram(app: ActivityManifest | null, name: string | undefined) {
  return !!app && (!name || app.id === name || app.match.processes.includes(name));
}

/** A reported app may start a worker early only with an explicit 7501 opt-in. */
export function supplementalExtension(
  record: ProgramStatusRecord | undefined, foreground: ActivityManifest | null,
  registered: readonly ActivityManifest[],
) {
  if (!record) return foreground;
  if (record.state !== "working" && !(record.state === "blocked" && !record.kind)) return null;
  if (matchesProgram(foreground, record.app)) return foreground;
  return registered.find((app) => app.activation_osc === 7501 && app.id === record.app) ?? null;
}

function displayText(value?: string) {
  // Treat program text as a short, single-line label outside the terminal.
  return value?.replace(/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu, "").trim();
}

export function programDetail(report: ProgramStatusRecord | ProgramReport) {
  const detail = [displayText(report.title), displayText(report.message),
    report.state === "blocked" && report.progress !== undefined ? report.progress + "%" : ""]
    .filter(Boolean).join(" · ");
  return [...detail].slice(0, 256).join("");
}

export type ProgramActivity = Exclude<TabActivity, { kind: "metric" }>;

export function programActivity(identity: ActivityIdentity, report: ProgramStatusRecord | ProgramReport): ProgramActivity | null {
  if (report.state !== "working" && report.state !== "blocked") return null;
  const detail = programDetail(report);
  const label = detail ? { ...identity, detail } : identity;
  if (report.state === "blocked") {
    const reason = report.kind === "permission" ? "approval" : report.kind ?? "other";
    return { ...label, kind: "attention", reason };
  }
  return report.progress === undefined ? { ...label, kind: "running" }
    : { ...label, kind: "progress", percent: report.progress };
}

export function programName(record: ProgramStatusRecord, registered: readonly ActivityManifest[]) {
  return registered.find((app) => app.id === record.app)?.name ?? record.app ?? record.id ?? "";
}

export function nativeActivity(record: ProgramStatusRecord, registered: readonly ActivityManifest[]) {
  return programActivity({ name: programName(record, registered), source: "osc7501" }, record);
}

/** Keep both sources independent. Native details win equivalent reports.
 * A worker can still detect a queued question or supply missing progress. */
export function combinedActivity(native: TabActivity | null, extension: TabActivity | null) {
  if (!native) return extension;
  if (native.kind === "attention") {
    return native.reason === "other" && extension?.kind === "attention" ? extension : native;
  }
  if (extension?.kind === "attention") return extension;
  if (native.kind === "running" && extension?.kind === "progress") return extension;
  return native;
}
