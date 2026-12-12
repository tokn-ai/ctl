import type { ComponentProps, ReactNode } from "react";
import type { useSessionAttachments } from "../../features/attachment/useSessionAttachments";
import { COMMAND_IDS } from "../../features/commands/terminalCommands";
import type { CommandArguments } from "../../features/commands/types";
import { useLocale } from "../../features/i18n/LocaleContext";
import { sessionKey, targetKey } from "../../features/targets/targets";
import type { TaskWorkspace } from "../../features/tasks/useTaskWorkspace";
import type { SessionSummary } from "../../lib/types";
import { TaskDetail } from "../tasks/TaskDetail";
import { SessionBanner } from "./SessionBanner";
import { SessionViewSurface } from "./SessionViewSurface";

type SurfaceProps = ComponentProps<typeof SessionViewSurface>;

interface TerminalWorkspaceCanvasProps {
  empty_workspace: ReactNode;
  hidden: boolean;
  interactions_blocked: boolean;
  input_blocked: boolean;
  shortcuts_ready: boolean;
  task_workspace: TaskWorkspace;
  active_tab: SessionSummary | null;
  selected_session_key?: SurfaceProps["selected_session_key"];
  focus_request?: SurfaceProps["focus_request"];
  attachment: Pick<ReturnType<typeof useSessionAttachments>,
    "state" | "has_cached_content" | "session_keys" | "controllers" | "connect"
    | "toggleInputLease" | "reconnect" | "reconnectOnInteraction">;
  renderer: SurfaceProps["renderer"];
  controls_container: SurfaceProps["controls_container"];
  prefix_settings: NonNullable<SurfaceProps["prefix_settings"]>;
  on_view: NonNullable<SurfaceProps["on_view"]>;
  on_live_output?: SurfaceProps["on_live_output"];
  on_pane_commands: NonNullable<SurfaceProps["on_pane_commands"]>;
  on_command(id: string, args?: CommandArguments): void;
  on_promoted: SurfaceProps["on_promoted"];
  on_dismiss(session: SessionSummary): Promise<void>;
  on_input: SurfaceProps["onInput"];
  on_ready: SurfaceProps["onReady"];
}

export function TerminalWorkspaceCanvas({
  empty_workspace, hidden, interactions_blocked, input_blocked, shortcuts_ready, task_workspace, active_tab,
  selected_session_key, focus_request, attachment, renderer, controls_container, prefix_settings, on_view, on_pane_commands,
  on_command, on_promoted, on_dismiss, on_input, on_ready, on_live_output,
}: TerminalWorkspaceCanvasProps) {
  const { t } = useLocale();
  const { active, activeTask: active_task } = task_workspace;
  const { state } = attachment;
  const { session, phase, error_code, message: attachment_message } = state;
  const show_empty = !!empty_workspace && !active && !active_tab && session === null && phase === "idle";
  const pane_hidden = show_empty || (!!active && !(active_task?.definition.execution_mode === "interactive" && active_task.active_run));
  const interactions_enabled = !hidden && !interactions_blocked && !show_empty;
  const saved_remote_tab = active_tab?.target.kind === "ssh";
  const ended_message = phase === "ended"
    ? attachment_message ?? t("shell.session_exited")
    : error_code === "session_not_found" ? t("shell.session_missing") : null;

  // Utility pages and noninteractive tasks hide the canvas without unmounting its
  // renderer, pane controls portal, or background attachments.
  return <section className="terminal-workspace" hidden={hidden}>
    {show_empty && empty_workspace}
    {active?.kind === "task" ? (
      <TaskDetail
        key={`${active.host_id}:${active.task_id}`}
        model={task_workspace}
        saved={task_workspace.activeSaved}
      />
    ) : null}
    <div className="terminal-pane" hidden={pane_hidden}>
      {active_tab && session === null ? (
        <SessionBanner
          severity="info"
          title={t("shell.session_disconnected")}
          message={saved_remote_tab ? t("shell.resume_saved_tab") : t("shell.local_not_connected")}
          action={{
            label: saved_remote_tab ? t("shell.connect_host") : t("shell.connect_session"),
            on_click: () => {
              if (saved_remote_tab) on_command(COMMAND_IDS.connectHost, { target_key: targetKey(active_tab.target) });
              else on_command(COMMAND_IDS.selectSession, { session_key: sessionKey(active_tab) });
            },
          }}
        />
      ) : null}
      <SessionViewSurface
        controls_container={controls_container}
        prefix_settings={prefix_settings}
        shortcuts_enabled={interactions_enabled && shortcuts_ready}
        input_enabled={interactions_enabled && !input_blocked}
        pane_visible={!hidden && !pane_hidden}
        on_command={on_command}
        on_pane_commands={on_pane_commands}
        on_live_output={on_live_output}
        on_view={on_view}
        open_session_keys={attachment.session_keys}
        session={session}
        selected_session_key={selected_session_key}
        focus_request={pane_hidden ? null : focus_request}
        shell_state={state.shell_state}
        renderer={renderer}
        input_owned={state.input_lease.owned_by_client}
        input_request={state.input_lease_request}
        input_feedback={state.message_kind === "input" ? attachment_message : null}
        on_toggle_input={attachment.toggleInputLease}
        on_promoted={on_promoted}
        on_select_terminal={(pane) => attachment.connect(pane, { resize_with_window: true, terminal_id: pane.terminal_id })}
        ended_message={ended_message}
        on_dismiss={() => { if (session) void on_dismiss(session); }}
        phase={phase}
        hasSession={session !== null}
        has_cached_content={attachment.has_cached_content}
        on_reconnect={attachment.reconnect}
        on_reconnect_interaction={attachment.reconnectOnInteraction}
        reconnect_available={error_code !== "protocol_version_mismatch"}
        reconnect_error={attachment_message}
        connection_state={state}
        retry_paused={error_code === "automatic_reconnect_timeout"}
        onInput={on_input}
        onReady={on_ready}
      />
      {attachment.controllers}
    </div>
  </section>;
}
