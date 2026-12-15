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
