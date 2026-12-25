import { missingAttachmentMessage } from "../../features/attachment/attachmentState";
import { translate, type Locale, type MessageValues } from "../../features/i18n/messages";
import type { ViewportMode } from "../../features/terminal/useViewportModes";
import type { PaneStatus } from "../../features/terminal/useFocusedPane";
import type { AttachmentViewState, ConnectionPhase, PromptPhase, ShellStateSummary } from "../../lib/types";
import { displayWorkingDirectory, runningCommand } from "../../lib/shellState";

interface StatusItem {
  key: string;
  label: string;
  title: string;
  tone: "normal" | "warning" | "danger";
}

export interface StatusField {
  name: string;
  value: string;
  copy_label: string;
  raw: string | null;
}

export interface StatusGroups {
  phase: ConnectionPhase | "missing";
  current_directory: StatusField | null;
  current_size: StatusItem | null;
  activity: StatusItem | null;
  alerts: StatusItem[];
  fields: StatusField[];
  rows: StatusItem[];
}

type Translate = (id: string, values?: MessageValues) => string;

function item(key: string, label: string, title: string, tone: StatusItem["tone"] = "normal"): StatusItem {
  return { key, label, title, tone };
}

function connectionStatus(phase: ConnectionPhase, t: Translate): StatusItem | null {
  if (phase === "idle" || phase === "attached") return null;
  const key = phase === "retry_wait" ? "waiting" : phase;
  const tone = phase === "error" ? "danger" : phase === "ended" ? "normal" : "warning";
  return item("connection", t(`status_detail.${key}`), t(`status_detail.${key}_hint`), tone);
}

function promptStatus(phase: PromptPhase, t: Translate): StatusItem | null {
  if (phase === "unknown") return null;
  const key = phase === "at_prompt" ? "ready" : phase;
  return item("activity", t(`status_detail.${key}`), t(`status_detail.${key}_hint`));
}

function inputStatus({ input_lease }: Pick<AttachmentViewState, "input_lease">, t: Translate) {
  if (input_lease.owned_by_client) {
    return item("input", t("status_detail.input"), t("status_detail.input_hint"));
  }
  const title = input_lease.held ? t("status_detail.view_other_hint") : t("status_detail.view_not_owned_hint");
  return item("input", t("status_detail.view"), title, "warning");
}

function layoutStatus({ resize_with_window, layout_lease }: AttachmentViewState, t: Translate, mode?: ViewportMode) {
  if (resize_with_window && layout_lease.owned_by_client && (!mode || mode === "resize")) {
    return item("layout", t("status_detail.layout_window"), t("status_detail.layout_window_hint"));
  }
  if (layout_lease.held && !layout_lease.owned_by_client) {
    return item("layout", t("status_detail.layout_other"), t("status_detail.layout_other_hint"));
  }
  if (resize_with_window && !layout_lease.owned_by_client) {
    return item("layout", t("status_detail.layout_waiting"), t("status_detail.layout_waiting_hint"), "warning");
  }
  if (mode === "scale") {
    return item("layout", t("layout.scale"), layout_lease.owned_by_client
      ? t("status_detail.layout_scale_owned_hint") : t("layout.scale_hint"));
  }
  const hint = layout_lease.owned_by_client ? t("status_detail.layout_fixed_owned_hint") : t("status_detail.layout_fixed_hint");
  return item("layout", t("status_detail.layout_fixed"), hint);
}

export function directoryField(shell: ShellStateSummary | null, locale: Locale, retained = false): StatusField | null {
  const path = shell && (displayWorkingDirectory(shell) || shell.cwd);
  return shell && path ? {
    name: translate(locale, retained ? "shell.last_known_folder" : "new_shell.working_directory"), value: path,
    copy_label: translate(locale, retained ? "status.copy_last_folder" : "status.copy_folder"), raw: shell.cwd,
  } : null;
}

export function createStatusGroups(
  state: AttachmentViewState, locale: Locale = "en", secondary?: PaneStatus, session_state = state, mode?: ViewportMode,
): StatusGroups {
  const t: Translate = (id, values) => translate(locale, id, values);
  const { shell_state: shell, session } = state;
  const pane = secondary ?? state;
  // A missing session retains its last screen. A disconnected session can recover.
  const missing = secondary ? secondary.missing && "pane.missing" : missingAttachmentMessage(state, session_state);
  const phase = missing ? "missing" : pane.phase;
  const live = phase === "attached";
  const retained = phase === "ended" || phase === "missing";
  const alerts: StatusItem[] = [];
  const rows: StatusItem[] = [];
  const fields: StatusGroups["fields"] = [];
  const connection = missing
    ? item("connection", t("tabs.short_missing"), t(missing), "warning")
    : connectionStatus(pane.phase, t);
  if (connection) alerts.push(connection);
  if (pane.history_gap && !pane.history_loading) {
    alerts.push(item("history", t("status_detail.history_gap"), t("status_detail.history_gap_hint"), "warning"));
  }

  let activity = null;
  const directory = directoryField(shell, locale, retained);
  if (shell) {
    if (live) activity = promptStatus(shell.prompt_phase, t);
    else if (!retained) {
      activity = item("activity", t("status_detail.last_known"), t("status_detail.last_known_hint"), "warning");
    }
    if (directory) fields.push(directory);
    if (live) {
      const command = runningCommand(shell);
      if (command) {
        fields.push({ name: t("status.command"), value: command, copy_label: t("status.copy_command"), raw: command });
      }
      const process = shell.foreground_process_name?.trim();
      if (process && process !== command?.trim()) {
        fields.push({ name: t("status.process"), value: process, copy_label: t("status.copy_process"), raw: process });
      }
    }
    if (shell.shell_type !== "unknown") {
      rows.push(item("shell", shell.shell_type, t("status_detail.shell", { shell: shell.shell_type })));
    }
    if (live && shell.tui_hint === "alternate_screen") {
      rows.push(item("tui", t("status_detail.tui"), t("status_detail.tui_hint")));
    }
  }
  // Input and geometry belong to each pane. The resize lease is shared by the view.
  if (live) rows.push(inputStatus(pane, t), layoutStatus(state, t, mode));
  const size = secondary ? secondary.size : session?.terminal_size_known === false ? null : session?.terminal_size;
  let pane_size = null;
  if (size) {
    const { columns, rows: lines } = size;
    pane_size = item("size", `${columns}×${lines}`, t("status_detail.pty_size", { columns, rows: lines }));
    rows.push(pane_size);
  }
  if (pane.history_limited && !pane.history_loading && !pane.history_gap) {
    rows.push(item("history", t("status_detail.history_limited"), t("status_detail.history_limited_hint")));
  }
  return { phase, current_directory: live || retained ? directory : null,
    current_size: live ? pane_size : null, activity, alerts, fields, rows };
}
