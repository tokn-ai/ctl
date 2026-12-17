import { readPreference, savePreference } from "../../lib/displayPreferences";

const preference = "ctmux.desktop.collapsed_hosts";

// targetKey falls back to an SSH destination for hosts without a stable ID.
// Keep display preferences for those groups in this window only.
export function isStableHostKey(key: unknown): key is string {
  return typeof key === "string" && (key === "local" || (key.startsWith("host:") && key.length > 5));
}

export function readCollapsedHosts(): ReadonlySet<string> {
  const value = readPreference(preference);
  if (value) {
    try {
      const keys: unknown = JSON.parse(value);
      if (Array.isArray(keys)) return new Set(keys.filter(isStableHostKey));
    } catch {
      // A malformed display preference should leave the sidebar usable.
    }
  }
  return new Set();
}

export function withHostDisclosure(current: ReadonlySet<string>, keys: readonly string[], collapse: boolean) {
  if (keys.every((key) => current.has(key) === collapse)) return current;
  const next = new Set(current);
  for (const key of keys) {
    if (collapse) next.add(key);
    else next.delete(key);
  }
  return next;
}

// Change only the groups the user acted on. Others may have been revealed
// temporarily, or may not have finished loading in this window yet.
export function rememberHostDisclosure(keys: readonly string[], collapse: boolean) {
  const saved = readCollapsedHosts();
  const next = withHostDisclosure(saved, keys.filter(isStableHostKey), collapse);
  if (next !== saved) savePreference(preference, next.size ? JSON.stringify([...next]) : null);
}
