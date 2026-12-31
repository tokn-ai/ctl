import { useState } from "react";
import { createPortal } from "react-dom";
import { useLocale } from "../../features/i18n/LocaleContext";
import { sameShellHost } from "../../features/sessions/shellFolders";
import type { FloatBounds, PaneAction, PaneReceipt, SessionSummary, SessionView } from "../../lib/types";
import { QuickInput, type QuickInputMode } from "../commands/QuickInput";

export interface PaneManagement {
  views: readonly { session: SessionSummary; view: SessionView }[];
  on_close(session: SessionSummary, receipt: PaneReceipt): void;
  on_empty(session: SessionSummary): Promise<void>;
}

interface Props {
  session: SessionSummary;
  view: SessionView;
  id?: string;
  configure_bounds?: boolean;
  management: PaneManagement;
  on_cancel(): void;
  on_apply(id: string, action: PaneAction, destination?: SessionView): void;
}

const centered = { left: 15, top: 15, width: 70, height: 70 };
const sides = ["left", "right", "above", "below"] as const;

function boundsFromText(text: string): FloatBounds | null {
  const parts = text.trim().split(/[\s,，]+/);
  if (parts.length !== 4 || parts.some((part) => !/^\d{1,3}$/.test(part))) return null;
  const [left, top, width, height] = parts.map(Number);
  if (width < 1 || height < 1 || left + width > 100 || top + height > 100) return null;
  return { left, top, width, height };
}

export function PaneArrangement({ session, view, id, configure_bounds, management, on_cancel, on_apply }: Props) {
  const { t } = useLocale();
  const [step, setStep] = useState<"placement" | "anchor" | "side" | "bounds" | "close">(configure_bounds ? "bounds" : "placement");
  const [error, setError] = useState<string | null>(null);
  const [anchor, setAnchor] = useState<{ id: string; name: string; view: SessionView }>();
  const layers = view.layout.kind === "layers" ? view.layout : null;
  const current = layers?.floating.find((pane) => pane.terminal_id === id);
  const bounds = current?.bounds ?? centered;
  const detached = layers?.detached ?? [];
  // Use the observation behind the choice as the revision guard. A later
  // refresh cannot silently change the pane the user picked.
  const candidates = [view, ...management.views
    .filter((entry) => entry.session.session_id !== session.session_id && sameShellHost(entry.session.target, session.target))
    .map((entry) => entry.view)];
  const anchors = candidates.flatMap((owner) => {
    const stack = owner.layout.kind === "layers" ? owner.layout.floating : [];
    return owner.panes.flatMap((pane, index) => {
      if (pane.terminal_id === id || stack.some((floating) => floating.terminal_id === pane.terminal_id)) return [];
      const name = owner.session_name + " · " + t("pane.number", { index: index + 1 });
      return [{ id: pane.terminal_id, name, view: owner }];
    });
  });

  let title = t(id ? "pane.arrange_title" : "pane.detached");
  let mode: QuickInputMode;
  let onSubmit: (value: string) => void;
  if (id && step === "bounds") {
    mode = { kind: "input", label: t("pane.percent_bounds"), select_initial: true,
      initial_value: [bounds.left, bounds.top, bounds.width, bounds.height].join(" ") };
    onSubmit = (value) => {
      const parsed = boundsFromText(value);
      if (parsed) on_apply(id, { kind: "float", bounds: parsed });
      else setError(t("pane.invalid_bounds"));
    };
  } else if (id && step === "anchor") {
    title = t("pane.move_anchor");
    mode = { kind: "pick", choices: anchors.map((item) => ({ id: item.id, label: item.name, detail: item.id })) };
    onSubmit = (value) => {
      const picked = anchors.find((item) => item.id === value);
      if (picked) { setAnchor(picked); setStep("side"); }
    };
  } else if (id && step === "side" && anchor) {
    title = t("pane.move_side", { name: anchor.name });
    mode = { kind: "pick", choices: sides.map((side) => ({ id: side, label: t("pane.side_" + side) })) };
    onSubmit = (value) => {
      const side = sides.find((choice) => choice === value);
      if (side) on_apply(id, { kind: "move", anchor_id: anchor.id, side, percent: 50 }, anchor.view);
    };
  } else if (id && step === "close") {
    title = t("pane.close_live");
    mode = { kind: "confirm", confirm_label: title, destructive: true };
    onSubmit = () => on_apply(id, { kind: "close" });
  } else {
    const choices = [];
    if (id) {
      if (anchors.length) choices.push({ id: "move", label: t("pane.move_to") });
      if (current) choices.push({ id: "dock", label: t("pane.dock") });
      if (!current || current !== layers?.floating[layers.floating.length - 1]) {
        choices.push({ id: "float", label: t(current ? "pane.raise" : "pane.float") });
      }
      choices.push({ id: "bounds", label: t("pane.position") },
        { id: "detach", label: t("pane.detach"), detail: t("pane.detach_description") },
        { id: "close", label: t("pane.close_live"), detail: t("pane.close_description") });
    }
    for (const member of detached) {
      const name = view.terminals.find((terminal) => terminal.terminal_id === member)?.name || member;
      choices.push({ id: member, group: t("pane.detached"), label: t("pane.dock_member", { name }), detail: member });
    }
    mode = { kind: "pick", choices };
    onSubmit = (choice) => {
      if (detached.includes(choice)) on_apply(choice, { kind: "dock" });
      else if (id && choice === "float") on_apply(id, { kind: "float", bounds });
      else if (id && (choice === "dock" || choice === "detach")) on_apply(id, { kind: choice });
      else if (choice === "move") setStep("anchor");
      else if (choice === "bounds" || choice === "close") setStep(choice);
    };
  }
  return createPortal(<QuickInput key={step} title={title} mode={mode} error={error}
    description={step === "close" ? t("pane.close_description") : view.session_name}
    onCancel={on_cancel} onSubmit={onSubmit} onChange={() => setError(null)}
    onBack={step === "placement" ? undefined : () => { setError(null); setStep(step === "side" ? "anchor" : "placement"); }}
  />, document.body);
}
