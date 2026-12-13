export interface TerminalLocation {
  session_key: string;
  terminal_id: string | null;
}

export function paneKey(session_key: string, terminal_id?: string) {
  return JSON.stringify([session_key, terminal_id]);
}

/** Returning from a workspace control should preserve the current split and Find field. */
export type PaneFocusRequest = TerminalLocation | {
  session_key: string;
  active_pane: true;
  reveal?: "pane" | "cursor" | "none";
};
