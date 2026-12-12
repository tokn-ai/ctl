import { createContext, useContext, useEffect, useMemo, useReducer, useState, type ReactNode } from "react";
import { adjustTextSize, DEFAULT_TEXT_SIZE, validTextSize, type TextSizeAction } from "./terminalTextSize";

const text_size_key = "ctmux.desktop.terminal_text_size";
const dim_panes_key = "ctmux.desktop.dim_inactive_panes";

function readPreference(key: string) {
  try {
    return localStorage.getItem(key);
  } catch {
    // Storage can be disabled in the webview.
    return null;
  }
}

function savePreference(key: string, value: string | null) {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch {
    // Changes still apply to every pane in this window.
  }
}

function readTextSize() {
  const size = Number(readPreference(text_size_key));
  return validTextSize(size) ? size : DEFAULT_TEXT_SIZE;
}

const TerminalTextSizeContext = createContext<{
  size: number;
  adjust(action: TextSizeAction): void;
}>({ size: DEFAULT_TEXT_SIZE, adjust: () => {} });

const PaneDimmingContext = createContext<{
  dim_inactive: boolean;
  setDimInactive(enabled: boolean): void;
}>({ dim_inactive: false, setDimInactive: () => {} });

export function TerminalAppearanceProvider({ children }: { children: ReactNode }) {
  const [size, adjust] = useReducer(adjustTextSize, undefined, readTextSize);
  const [dim_inactive, setDimInactive] = useState(() => readPreference(dim_panes_key) === "true");
  useEffect(() => {
    savePreference(text_size_key, size === DEFAULT_TEXT_SIZE ? null : String(size));
  }, [size]);
  useEffect(() => {
    savePreference(dim_panes_key, dim_inactive ? "true" : null);
  }, [dim_inactive]);

  // Changing focus cues should not invalidate text measurements.
  const text = useMemo(() => ({ size, adjust }), [size]);
  const dimming = useMemo(() => ({ dim_inactive, setDimInactive }), [dim_inactive]);
  return (
    <TerminalTextSizeContext.Provider value={text}>
      <PaneDimmingContext.Provider value={dimming}>{children}</PaneDimmingContext.Provider>
    </TerminalTextSizeContext.Provider>
  );
}

export function useTerminalTextSize() {
  return useContext(TerminalTextSizeContext);
}

export function usePaneDimming() {
  return useContext(PaneDimmingContext);
}
