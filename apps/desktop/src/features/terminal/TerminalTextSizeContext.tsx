import { createContext, useContext, useEffect, useMemo, useReducer, type ReactNode } from "react";
import { adjustTextSize, DEFAULT_TEXT_SIZE, validTextSize, type TextSizeAction } from "./terminalTextSize";

const storage_key = "ctmux.desktop.terminal_text_size";

function readTextSize() {
  try {
    const size = Number(localStorage.getItem(storage_key));
    if (validTextSize(size)) return size;
  } catch {
    // Storage can be disabled in the webview.
  }
  return DEFAULT_TEXT_SIZE;
}

const TerminalTextSizeContext = createContext<{
  size: number;
  adjust(action: TextSizeAction): void;
}>({ size: DEFAULT_TEXT_SIZE, adjust: () => {} });

export function TerminalTextSizeProvider({ children }: { children: ReactNode }) {
  const [size, adjust] = useReducer(adjustTextSize, undefined, readTextSize);
  useEffect(() => {
    try {
      if (size === DEFAULT_TEXT_SIZE) localStorage.removeItem(storage_key);
      else localStorage.setItem(storage_key, String(size));
    } catch {
      // Changes still apply to every pane in this window.
    }
  }, [size]);
  const value = useMemo(() => ({ size, adjust }), [size]);
  return <TerminalTextSizeContext.Provider value={value}>{children}</TerminalTextSizeContext.Provider>;
}

export function useTerminalTextSize() {
  return useContext(TerminalTextSizeContext);
}
