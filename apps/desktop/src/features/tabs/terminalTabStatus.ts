import type { AttachmentViewState, SessionSummary } from "../../lib/types";

type TabStatusKind = "live" | "saved" | "connecting" | "reconnecting"
  | "disconnected" | "ended" | "missing" | "error";

export function terminalTabStatus(
  session: SessionSummary,
  attachment?: AttachmentViewState,
): { kind: TabStatusKind; label_id: string } {
  // A saved session can still be running on the daemon without a live tab attachment.
  let kind: TabStatusKind = session.status === "missing" ? "missing"
    : session.status === "exited" ? "ended" : "saved";
  switch (attachment?.phase) {
    case "attached": kind = "live"; break;
    case "connecting": kind = "connecting"; break;
    case "reconnecting":
    case "retry_wait": kind = "reconnecting"; break;
    case "disconnected": kind = attachment.error_code === "session_not_found" ? "missing" : "disconnected"; break;
    case "ended": kind = "ended"; break;
    case "error":
      kind = attachment.error_code === "session_not_found" ? "missing"
        : attachment.error_code === "automatic_reconnect_timeout" ? "disconnected" : "error";
      break;
  }
  return { kind, label_id: `tabs.status_${kind}` };
}
