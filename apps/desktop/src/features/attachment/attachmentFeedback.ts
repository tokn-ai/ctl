import type { AttachmentViewState, InputControl } from "../../lib/types";
import { message, type DisplayText, type LocalizedMessage } from "../i18n/messages";

export function inputRequestDescription({ by_client, request, requester }: NonNullable<InputControl["pending"]>) {
  if (by_client) return message("pane.input_waiting");
  if (request.mode === "acquire") return message("pane.input_acquire", { requester });
  return "idle_ms" in request.timeout
    ? message("pane.input_borrow_idle", { requester, seconds: request.timeout.idle_ms / 1000 })
    : message("pane.input_borrow_duration", { requester, seconds: request.timeout.duration_ms / 1000 });
}

export interface AttachmentFeedback {
  message: DisplayText | null;
  action: {
    kind: "reconnect" | "connect_host" | "recover_components";
    label: LocalizedMessage;
  } | null;
}

/** Share recovery capabilities between the session banner and its notification. */
export function attachmentFeedback(
  state: Pick<AttachmentViewState, "session" | "phase" | "error_code" | "message">,
  windows_client = /^Win/i.test(globalThis.navigator?.platform ?? ""),
): AttachmentFeedback {
  const { session, phase, error_code, message: detail } = state;
  if (!session || !["error", "disconnected", "retry_wait"].includes(phase))
    return { message: detail, action: null };
  if (error_code === "protocol_version_mismatch") {
    if (phase !== "error") return { message: detail, action: null };
    // Restart local daemon targets the Windows endpoint, which owns a
    // different set of sessions from the built-in WSL endpoint.
    if (session.target.kind === "local_wsl") {
      return { message: detail ? message("attachment.wsl_guidance", { detail }) : null, action: null };
    }
    if (session.target.kind === "ssh" && (windows_client || session.target.remote_platform === "windows")) {
      const guidance = session.target.remote_platform === "windows" ? "attachment.windows_guidance" : "attachment.remote_guidance";
      return {
        message: detail ? message(guidance, { detail }) : null,
        action: { kind: "connect_host", label: message("attachment.connect_host") },
      };
    }
    return {
      message: detail,
      action: { kind: "recover_components", label: message(session.target.kind === "ssh" ? "attachment.update_remote" : "attachment.restart_local") },
    };
  }
  if (error_code === "windows_remote_agent_setup_required") {
    const { target } = session;
    const can_connect = phase === "error" && target.kind === "ssh";
    return {
      message: can_connect && target.remote_platform === "windows" && !target.unavailable
        ? message("attachment.windows_setup_required") : detail,
      action: can_connect ? { kind: "connect_host", label: message("attachment.connect_host") } : null,
    };
  }
  return { message: detail, action: { kind: "reconnect", label: message("session.reconnect") } };
}
