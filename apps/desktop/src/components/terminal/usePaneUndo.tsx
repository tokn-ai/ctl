import { useEffect, useRef, useState } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { errorCode } from "../../lib/errors";
import { editPane, sessionView } from "../../lib/tauri";
import type { PaneReceipt, SessionSummary, SessionView } from "../../lib/types";

interface Pending {
  session: SessionSummary;
  receipt: PaneReceipt;
  deadline: number;
}

/** Window-local undo survives a tab disappearing. Never put tickets in the workspace. */
export function usePaneUndo(options: {
  disabled: boolean;
  views: readonly { view: SessionView }[];
  restored(session: SessionSummary, view: SessionView, terminal_id: string): Promise<void>;
  failed(error: unknown): void;
}) {
  const { t } = useLocale();
  const [stack, setStack] = useState<Pending[]>([]);
  const [busy, setBusy] = useState(false);
  const sending = useRef(false);
  const current = stack[stack.length - 1];
  useEffect(() => {
    if (!current) return;
    const timer = setTimeout(() => setStack((old) => old.filter((item) => item.deadline > Date.now())),
      Math.max(0, current.deadline - Date.now()));
    return () => clearTimeout(timer);
  }, [current]);

  function remember(session: SessionSummary, receipt: PaneReceipt) {
    if (!receipt.undo) return;
    // The remote wall clock may differ. The daemon checks its own monotonic deadline.
    const deadline = Date.now() + 60_000;
    setStack((old) => [...old.filter((item) => item.deadline > Date.now()), { session, receipt, deadline }]);
  }

  async function undo() {
    if (!current?.receipt.undo || sending.current || options.disabled) return;
    const { session, receipt } = current;
    sending.current = true;
    setBusy(true);
    try {
      const observed = options.views.find(({ view }) => view.view_id === receipt.view_id)?.view;
      const restored = await editPane(session.target, receipt.terminal_id, { kind: "undo", ticket: current.receipt.undo.ticket }, observed);
      setStack((old) => old.filter((item) => item !== current));
      const view = await sessionView(session.target, { kind: "get", session_id: restored.session_id });
      if (view) await options.restored(session, view, restored.terminal_id);
    } catch (error) {
      // A killed or exited process has no remaining hold. A transient
      // transport failure still leaves a chance to use the same ticket.
      if (errorCode(error) === "session_not_found") setStack((old) => old.filter((item) => item !== current));
      options.failed(error);
    } finally {
      sending.current = false;
      setBusy(false);
    }
  }

  const notice = current && <div className="pane-undo" role="status">
    <span>{t("pane.closed_live", { name: current.session.name })}</span>
    <button type="button" disabled={busy || options.disabled} onClick={() => void undo()}>{t("pane.undo_live")}</button>
  </div>;
  return { remember, notice };
}
