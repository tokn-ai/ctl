export interface TerminalLocation {
  session_key: string;
  terminal_id: string | null;
}

/** Returning from a workspace control should preserve the current split and Find field. */
export type PaneFocusRequest = TerminalLocation | { session_key: string; active_pane: true };
