import { useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useCommandScope } from "../../features/commands/CommandContext";
import { QUICK_INPUT_IDS } from "../../features/commands/commandIds";
import { useLocale } from "../../features/i18n/LocaleContext";
import type { PaneFocusRequest } from "../../features/terminal/terminalLocation";
import { adjacentPane, type PaneRect } from "../../features/terminal/viewLayout";
import { displayWorkingDirectory, shellActivity } from "../../lib/shellState";
import type { ShellStateSummary, TerminalSize } from "../../lib/types";
import { QuickInputFrame } from "../commands/QuickInputFrame";
import { DirectoryLabel } from "../ui/DirectoryLabel";
import { Icon } from "../ui/Icon";
import { suppressKeyRepeats } from "../ui/keyRelease";
import { panePixelRect } from "./paneViewport";
import "./PanePicker.css";

export interface PanePickerControl {
  origin: string | null;
  show(origin: string): void;
  dismiss(focus?: PaneFocusRequest): void;
}

interface Props {
  panes: readonly PaneRect[];
  names: ReadonlyMap<string, string>;
  shells?: ReadonlyMap<string, ShellStateSummary>;
  zoom_size?: TerminalSize;
  exited?: ReadonlySet<string>;
  focused: string;
  viewport: HTMLElement | null;
  cell: { width: number; height: number };
  on_select(terminal_id: string): void;
  on_cancel(): void;
}

/** Fit badges to the visible part of each pane. Fall back to a list for small or offscreen targets. */
function usePaneBounds(viewport: HTMLElement | null, panes: readonly PaneRect[], cell: Props["cell"]) {
  const [bounds, setBounds] = useState<{ frame: DOMRect; canvas: DOMRect } | null>(null);
  useLayoutEffect(() => {
    const canvas = viewport?.querySelector(".view-panes");
    if (!viewport || !canvas) return;
    // The canvas origin includes both scroll offsets and any centering margins.
    const measure = () => setBounds({ frame: viewport.getBoundingClientRect(), canvas: canvas.getBoundingClientRect() });
    measure();
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
    observer?.observe(viewport);
    observer?.observe(canvas);
    const alignment = new MutationObserver(measure);
    alignment.observe(viewport, { attributes: true, attributeFilter: ["data-centered"] });
    viewport.addEventListener("scroll", measure);
    window.addEventListener("resize", measure);
    return () => {
      observer?.disconnect();
      alignment.disconnect();
      viewport.removeEventListener("scroll", measure);
      window.removeEventListener("resize", measure);
    };
  }, [viewport]);
  if (!viewport || !bounds || bounds.frame.width < 280 || bounds.frame.height < 140) return null;
  const { frame, canvas } = bounds;
  const boxes = panes.map((pane) => {
    const rect = panePixelRect(pane, cell);
    const x = canvas.left + rect.left;
    const y = canvas.top + rect.top;
    const left = Math.max(frame.left, x);
    const top = Math.max(frame.top, y);
    const width = Math.min(frame.right, x + rect.width) - left;
    const height = Math.min(frame.bottom, y + rect.height) - top;
    return { left, top, width, height };
  });
  return boxes.every(({ width, height }) => width >= 136 && height >= 94) ? boxes : null;
}

export function PanePicker({ panes, names, shells, zoom_size, exited, focused, viewport, cell, on_select, on_cancel }: Props) {
  const { t } = useLocale();
  const title = t(zoom_size ? "pane.switch_zoom" : "pane.select");
  const zoom_hint_id = useId();
  // Hidden panes have no selectable area on a zoomed grid.
  const boxes = usePaneBounds(zoom_size ? null : viewport, panes, cell);
  const buttons = useRef(new Map<string, HTMLButtonElement>());
  const [highlight, setHighlight] = useState(focused);
  const [digits, setDigits] = useState("");
  const category = t("command.category_dialog");
  const dispatcher = useCommandScope({
    commands: [
      { id: QUICK_INPUT_IDS.cancel, category, title: t("common.close"), enabled: true, run: on_cancel },
      { id: QUICK_INPUT_IDS.accept, category, title, enabled: true,
        run: ({ value = highlight } = {}) => {
          if (panes.some((pane) => pane.terminal_id === value)) on_select(value);
        } },
    ],
  });
  const cancel = () => { dispatcher.execute(QUICK_INPUT_IDS.cancel); };
  const select = (value: string) => { dispatcher.execute(QUICK_INPUT_IDS.accept, { value }); };
  function focus(id: string) {
    buttons.current.get(id)?.focus();
  }

  return createPortal(
    <QuickInputFrame title={title} className={`pane-picker ${boxes ? "is-spatial" : "is-list"}`} onDismiss={cancel}
      described_by={zoom_size ? zoom_hint_id : undefined}
      onKeyDown={(event) => {
        if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
        const key = event.key;
        if (/^[0-9]$/.test(key)) {
          event.preventDefault();
          if (event.repeat) return;
          const number = Number(digits + key);
          if (!number || number > panes.length) return;
          const target = panes[number - 1].terminal_id;
          // For 10+ panes, Enter confirms a number that is also a prefix.
          if (number * 10 > panes.length) {
            suppressKeyRepeats(event);
            select(target);
          } else {
            focus(target);
            setDigits(String(number));
          }
        } else if (key === "Backspace") {
          event.preventDefault();
          const next = digits.slice(0, -1);
          focus(next ? panes[Number(next) - 1].terminal_id : focused);
          setDigits(next);
        } else if (key.startsWith("Arrow")) {
          event.preventDefault();
          const direction = key.slice(5).toLowerCase();
          const step = direction === "left" || direction === "up" ? -1 : 1;
          const index = panes.findIndex((pane) => pane.terminal_id === highlight);
          const next = boxes ? adjacentPane(panes, highlight, direction)
            : panes[(index + step + panes.length) % panes.length].terminal_id;
          if (next) focus(next);
          setDigits("");
        } else if (key === "Enter" && event.target instanceof HTMLElement && !event.target.closest(".pane-picker-close")) {
          event.preventDefault();
          suppressKeyRepeats(event);
          select(highlight);
        }
      }}>
      <header className="pane-picker-heading">
        <Icon name="panes" />
        <strong>{title}</strong>
        <span>{digits ? t("pane.select_number", { number: digits }) : t("pane.select_hint")}</span>
        <button type="button" className="pane-picker-close" aria-label={t("common.close")} onClick={cancel}>
          <Icon name="close" size={14} />
        </button>
      </header>
      {zoom_size && <p className="pane-picker-zoom-hint" id={zoom_hint_id}>{t("pane.switch_zoom_hint")}</p>}
      <div className="pane-picker-options">
        {panes.map(({ terminal_id, width, height }, index) => {
          const current = terminal_id === focused;
          const label = names.get(terminal_id) || t("pane.number", { index: index + 1 });
          const ended = exited?.has(terminal_id);
          const shell = ended ? undefined : shells?.get(terminal_id);
          const activity = shellActivity(shell);
          const directory = shell && displayWorkingDirectory(shell);
          const status = ended ? t("pane.picker_exited")
            : current && zoom_size ? `${zoom_size.columns} × ${zoom_size.rows}` : `${width} × ${height}`;
          const context = [label, activity !== label && activity, directory !== label && directory,
            status, current && t("pane.current")].filter(Boolean).join(" · ");
          return <button key={terminal_id} className="pane-picker-option" type="button"
            aria-label={`${index + 1} ${context}`}
            ref={(button) => {
              if (button) buttons.current.set(terminal_id, button);
              else buttons.current.delete(terminal_id);
            }}
            style={boxes?.[index]} aria-current={current || undefined} autoFocus={current}
            onFocus={() => { setHighlight(terminal_id); setDigits(""); }}
            onClick={() => select(terminal_id)}>
            <span className="pane-picker-badge">
              <kbd>{index + 1}</kbd>
              <span className="pane-picker-title">
                <strong dir="auto" title={label}>{label}</strong>
                {activity && activity !== label && <bdi title={activity}>{activity}</bdi>}
              </span>
              <span className="pane-picker-details">
                {directory && directory !== label && <DirectoryLabel directory={directory} />}
                <small>{status}
                  {current && <span> · {t("pane.current")}</span>}
                </small>
              </span>
            </span>
          </button>;
        })}
      </div>
    </QuickInputFrame>,
    document.body,
  );
}
