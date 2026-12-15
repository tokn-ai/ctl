import { runningCommand } from "../../lib/shellState";
import type { ShellStateSummary } from "../../lib/types";
import { parseCommandLineWithFeedback } from "../tasks/commandLine";

type ForegroundApp = "htop" | "cargo" | "codex";

function executable(name: string): string {
  return name.slice(Math.max(name.lastIndexOf("/"), name.lastIndexOf("\\")) + 1).toLowerCase().replace(/\.(?:exe|cmd)$/u, "");
}

function nativeApp(name: string): ForegroundApp | null {
  if (name === "htop" || name === "cargo" || name === "codex") return name;
  // Some standalone Codex distributions retain the target triple. Linux
  // process names from /proc can be truncated to the first 15 bytes.
  if (/^codex-(?:x86_64-un|aarch64-u|(?:x86_64|aarch64)-(?:unknown-linux-(?:gnu|musl)|apple-darwin|pc-windows-msvc))$/u.test(name)) {
    return "codex";
  }
  return null;
}

const wrappers = new Set(["env", "sudo", "command", "exec", "time", "nohup", "nice"]);
const launchers = new Set(["node", "nodejs", "npx", "bun", "bunx", "pnpm"]);

/** Prefer the OS foreground process. A shell command is only a fallback for
 * missing process metadata and known wrappers, never a substring search. */
export function foregroundApp(shell: ShellStateSummary | null | undefined): ForegroundApp | null {
  const process = executable(shell?.foreground_process_name?.trim() ?? "");
  if (process && !wrappers.has(process) && !launchers.has(process) && process !== "rustup") return nativeApp(process);
  const command = runningCommand(shell);
  if (!command) return null;
  const { words } = parseCommandLineWithFeedback(
    shell?.shell_type === "pwsh" || shell?.shell_type === "cmd" ? command.replace(/\\/g, "/") : command,
  );
  let i = 0;
  while (i < words.length) {
    const token = words[i++];
    if (/^[a-zA-Z_][a-zA-Z_0-9]*=/u.test(token)) continue;
    const name = executable(token);
    if (wrappers.has(name)) {
      if (words[i] === "--") i++;
      else if ((name === "sudo" && words[i] === "-u") || (name === "nice" && words[i] === "-n")) i += 2;
      continue;
    }
    if (name === "rustup" && words[i] === "run" && words[i + 2] === "cargo") return "cargo";
    if (launchers.has(name)) {
      if (words[i] === "exec" || words[i] === "-y" || words[i] === "--yes") i++;
      const entry = executable(words[i] ?? "");
      return entry === "codex" || entry === "codex.js" ? "codex" : null;
    }
    return nativeApp(name);
  }
  return null;
}

/** Read htop's displayed meters only. A row may contain several side-by-side
 * meters, and a configuration may mix an aggregate with per-core meters. */
export function htopCpu(lines: readonly string[]): number | null {
  const cores = new Map<string, number>();
  for (const line of lines) {
    for (const meter of line.matchAll(/(?:^|\s)(Avg|CPU|(?:CPU\s*)?\d{1,4}[a-z]?)\s*\[([^\[\]]*)\]/gi)) {
      const percent = /(?:^|[^\d.,+-])(\d{1,3}(?:[.,]\d+)?)\s*%/u.exec(meter[2]);
      if (!percent) continue;
      const usage = Number(percent[1].replace(",", "."));
      if (usage > 100) continue;
      const label = meter[1].toLowerCase();
      if (label === "avg" || label === "cpu") return usage;
      cores.set(label.replace(/^cpu\s*/u, ""), usage);
    }
  }
  if (!cores.size) return null;
  let total = 0;
  for (const usage of cores.values()) total += usage;
  return total / cores.size;
}

/** Fallback for Cargo versions and terminals without OSC progress. Inspect
 * the current screen from the bottom so a fresh build supersedes old output. */
export function cargoProgress(lines: readonly string[]): number | "indeterminate" | "done" | null {
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = lines[i].trimStart();
    if (/^(?:Finished\s+.*(?:\bprofile\b|target\(s\))|error: (?:could not compile|build failed|failed to build)\b)/u.test(line)) return "done";
    if (/^(?:Compiling|Checking|Downloading)\s+\S/u.test(line)) return "indeterminate";
    const progress = /^Building\s+\[=*>? *\]\s+(\d+)\/(\d+)(?=[:\s]|$)/u.exec(line);
    if (!progress) continue;
    const current = Number(progress[1]);
    const total = Number(progress[2]);
    if (!Number.isSafeInteger(total) || total === 0 || current > total) return null;
    return Math.floor(100 * current / total);
  }
  return null;
}

/** xterm strips the OSC identifier 9 and the string terminator. */
export function oscProgress(payload: string): number | "indeterminate" | "done" | null {
  const match = /^4;([0-4])(?:;(\d{0,3}))?$/u.exec(payload);
  if (!match) return null;
  const value = match[2] ? Number(match[2]) : null;
  if (value !== null && value > 100) return null;
  switch (match[1]) {
    case "0":
    case "2": return "done";
    case "3": return "indeterminate";
    default: return value;
  }
}
