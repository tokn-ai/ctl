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
