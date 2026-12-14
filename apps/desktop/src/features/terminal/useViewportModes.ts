import { useCallback, useEffect, useState } from "react";
import { readPreference, savePreference } from "../../lib/displayPreferences";

export type ViewportMode = "fixed" | "scale" | "resize";
type LocalMode = Exclude<ViewportMode, "resize">;
const preference = "ctmux.desktop.viewport_modes";

function readModes() {
  const modes = new Map<string, LocalMode>();
  try {
    const saved: unknown = JSON.parse(readPreference(preference) ?? "{}");
    if (saved && typeof saved === "object" && !Array.isArray(saved)) {
      for (const [key, mode] of Object.entries(saved)) {
        if (mode === "fixed" || mode === "scale") modes.set(key, mode);
      }
    }
  } catch {
    // Invalid preferences fall back to the current resize owner.
  }
  return modes;
}

/** The live follow flag also turns off on lease loss. Only explicit local
 * choices should prevent the next successful acquisition from following. */
export function useViewportModes() {
  const [modes, setModes] = useState(readModes);
  useEffect(() => {
    savePreference(preference, modes.size ? JSON.stringify(Object.fromEntries(modes)) : null);
  }, [modes]);

  const select = useCallback((key: string, mode: ViewportMode) => {
    setModes((previous) => {
      if (previous.get(key) === (mode === "resize" ? undefined : mode)) return previous;
      const next = new Map(previous);
      if (mode === "resize") next.delete(key);
      else next.set(key, mode);
      return next;
    });
  }, []);

  const retain = useCallback((open: ReadonlySet<string>) => {
    setModes((previous) => {
      const next = new Map([...previous].filter(([key]) => open.has(key)));
      return next.size === previous.size ? previous : next;
    });
  }, []);

  return { modes, select, retain };
}

export function viewportMode(local: LocalMode | undefined, owned: boolean, following: boolean): ViewportMode {
  return local ?? (owned && following ? "resize" : "scale");
}
