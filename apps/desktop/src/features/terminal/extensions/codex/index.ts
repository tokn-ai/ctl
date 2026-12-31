import { defineExtension, type AttentionReason } from "../api";
import manifest from "./extension.json";
import { codexActivity, codexProgramStatus, type CodexDialogStatus, type CodexProgramStatus } from "./signals";

interface Hints {
  codex?: CodexProgramStatus;
  dialogs?: Map<string, CodexDialogStatus["status"]>;
  started?: boolean;
  completed?: boolean;
  title?: string;
  notification?: boolean;
}

export default defineExtension<Hints>({
  ...manifest,
  onOsc(hints, code, payload) {
    if (code === 9) {
      if (payload && !payload.startsWith("4;")) hints.notification = true;
      return;
    }
    const status = codexProgramStatus(payload);
    if (!status) return;
    if (typeof status === "object") {
      (hints.dialogs ??= new Map()).set(status.id, status.status);
      return;
    }
    // A result and the following idle or working state can share a write.
    if (status === "done" || status === "error") hints.completed = true;
    if (status === "working") {
      hints.started = true;
      hints.completed = false;
    }
    hints.codex = status;
  },
  onTitleChange(hints, title) {
    hints.title = title;
  },
  matchSignal(hints) {
    if (hints.codex && hints.codex !== "clear") return "activate";
    if (hints.dialogs) for (const status of hints.dialogs.values()) {
      if (status !== "clear") return "activate";
    }
    if (hints.codex || hints.dialogs) return "clear";
  },

  create(ctx) {
    ctx.setUnreadPolicy("completion");
    let root: CodexProgramStatus | undefined;
    let dialog: { id: string; reason: AttentionReason } | undefined;
    let result_seen = false;

    // OSC can continue reporting work while the user can answer a question.
    // Restore the underlying state as soon as the queue disappears.
    function queueStatus() {
      return root === "working" || root === "other" ? root : undefined;
    }

    function show(state: CodexProgramStatus | "unknown", notify: boolean) {
      switch (state) {
        case "unknown": return;
        case "working": return ctx.setRunning(true);
        case "question": case "approval": case "other": return ctx.setAttention(state);
        default: return notify ? ctx.complete() : ctx.clear();
      }
    }

    return {
      onOutput(hints) {
        const { codex, dialogs, started, completed } = hints ?? {};
        if (dialogs || (codex && codex !== queueStatus())) {
          if (codex) root = codex;
          // Startup dialogs can cover a turn. Only the matching clear removes one.
          if (dialogs) for (const [id, status] of dialogs) {
            if (status !== "clear") dialog = { id, reason: status };
            else if (dialog?.id === id) dialog = undefined;
          }
          if (started || codex === "working") result_seen = false;
          const result = completed || codex === "done" || codex === "error";
          const notify = result && !result_seen;
          if (result) result_seen = true;
          if (!dialog && queueStatus()) return "now";
          show(dialog?.reason ?? root ?? "idle", notify);
          if (!dialog && (!root || root === "clear")) ctx.release();
          return "skip";
        }
        if (dialog || (root && !queueStatus())) return "skip";
        if (!root && (hints?.title || hints?.notification)) return "now";
      },
      onScreenChange(lines, hints) {
        const state = codexActivity({
          title: hints?.title ?? null,
          lines,
          notification: !!hints?.notification,
          program_status: ctx.nativeState === "working" ? "working" : queueStatus(),
        });
        // Explicit daemon state owns the turn. Only report additional UI
        // prompts, clearing the local overlay as soon as they disappear.
        if (ctx.nativeState) {
          if (state === "question") ctx.reportStatus({ state: "blocked", kind: "question" });
          else ctx.clear();
          return;
        }
        show(state, state === "idle" && ctx.activity?.kind === "running");
      },
    };
  },
});
