import { runningCommand } from "../../lib/shellState";
import type { ShellStateSummary } from "../../lib/types";
import { parseCommandLineWithFeedback } from "../tasks/commandLine";
import type { ActivityExtension } from "./extensions/api";
import { extensions } from "./extensions";

function executable(name: string): string {
  return name.slice(Math.max(name.lastIndexOf("/"), name.lastIndexOf("\\")) + 1).toLowerCase().replace(/\.(?:exe|cmd)$/u, "");
}

const wrappers = new Set(["env", "sudo", "command", "exec", "time", "nohup", "nice"]);
const launchers = new Set(["node", "nodejs", "npx", "bun", "bunx", "pnpm"]);

/** Prefer the OS foreground process. A shell command is only a fallback for
 * missing process metadata and known wrappers, never a substring search. */
export function foregroundExtension(
  shell: ShellStateSummary | null | undefined,
  registered: readonly ActivityExtension[] = extensions,
): ActivityExtension | null {
  const native = (name: string) => registered.find((app) => {
    if (app.match.processes.includes(name)) return true;
    try {
      return app.matchesProcess?.(name);
    } catch {
      return false;
    }
  }) ?? null;
  const process = executable(shell?.foreground_process_name?.trim() ?? "");
  if (process && !wrappers.has(process) && !launchers.has(process) && process !== "rustup") return native(process);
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
    if (name === "rustup" && words[i] === "run") return native(executable(words[i + 2] ?? ""));
    if (launchers.has(name)) {
      if (words[i] === "exec" || words[i] === "-y" || words[i] === "--yes") i++;
      const entry = executable(words[i] ?? "");
      return registered.find((app) => app.match.launchers?.includes(entry)) ?? null;
    }
    return native(name);
  }
  return null;
}
