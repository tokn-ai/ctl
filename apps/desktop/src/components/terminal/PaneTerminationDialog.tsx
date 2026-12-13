import { createPortal } from "react-dom";
import { useLocale } from "../../features/i18n/LocaleContext";
import type { SessionSummary, SessionView } from "../../lib/types";
import { QuickInput } from "../commands/QuickInput";
import { SessionActionTarget } from "../sessions/SessionActionDialog";
import "./PaneTerminationDialog.css";

export interface PaneTermination {
  session_key: string;
  view_id: string;
  revision: string;
  terminal_id: string;
  label: string;
}

export interface PaneTerminationControl {
  pending: PaneTermination | null;
  show(target: PaneTermination): void;
  dismiss(): void;
}

interface Props {
  target: PaneTermination;
  session: SessionSummary;
  view: SessionView;
  pane_number: number;
  on_cancel(): void;
  on_confirm(): void;
}

export function PaneTerminationDialog({ target, session, view, pane_number, on_cancel, on_confirm }: Props) {
  const { t } = useLocale();
  const title = t("pane.terminate");
  return createPortal(<QuickInput
    title={title}
    description={<>
      <SessionActionTarget session={session} layout={view.layout} pane={{ terminal_id: target.terminal_id, index: pane_number }} />
      <bdi className="pane-termination-label">{target.label}</bdi>
      {t(view.panes.length === 1 ? "pane.terminate_last" : "pane.terminate_confirm")}
    </>}
    mode={{ kind: "confirm", confirm_label: title, destructive: true }}
    onCancel={on_cancel}
    onSubmit={on_confirm}
  />, document.body);
}
