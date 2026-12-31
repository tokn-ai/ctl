import type { ComponentProps, ReactNode } from "react";
import { missingAttachmentMessage } from "../../features/attachment/attachmentState";
import type { useSessionAttachments } from "../../features/attachment/useSessionAttachments";
import type { CommandArguments } from "../../features/commands/types";
import { useLocale } from "../../features/i18n/LocaleContext";
import { sessionKey } from "../../features/targets/targets";
import type { TaskWorkspace } from "../../features/tasks/useTaskWorkspace";
import type { SessionSummary, TerminalSize } from "../../lib/types";
import { TerminalGridIndicator } from "./TerminalGridIndicator";
import { TaskDetail } from "../tasks/TaskDetail";
import { SessionViewSurface } from "./SessionViewSurface";

type SurfaceProps = ComponentProps<typeof SessionViewSurface>;

interface TerminalWorkspaceCanvasProps {
  start_view: ReactNode;
  hidden: boolean;
  interactions_blocked: boolean;
  input_blocked: boolean;
  shortcuts_ready: boolean;
  task_workspace: TaskWorkspace;
  live_grid_size: TerminalSize | null;
  fitted_size?: number;
  center_canvas?: boolean;
  selected_session_key?: SurfaceProps["selected_session_key"];
  focus_request?: SurfaceProps["focus_request"];
  pane_picker?: SurfaceProps["pane_picker"];
  pane_termination: SurfaceProps["pane_termination"];
  pane_management?: SurfaceProps["pane_management"];
  attachment: Pick<ReturnType<typeof useSessionAttachments>,
    "state" | "session_state" | "has_cached_content" | "session_keys" | "controllers" | "replacePrimary"
    | "toggleInputLease" | "reconnect" | "reconnectOnInteraction">;
  renderer: SurfaceProps["renderer"];
  controls_container: SurfaceProps["controls_container"];
  prefix_settings: NonNullable<SurfaceProps["prefix_settings"]>;
  on_view: NonNullable<SurfaceProps["on_view"]>;
  on_live_output?: SurfaceProps["on_live_output"];
  on_focused_pane?: SurfaceProps["on_focused_pane"];
  on_pane_commands: NonNullable<SurfaceProps["on_pane_commands"]>;
  on_command(id: string, args?: CommandArguments): void;
  on_promoted: SurfaceProps["on_promoted"];
  on_dismiss(session: SessionSummary): Promise<void>;
  on_input: SurfaceProps["onInput"];
  on_ready: SurfaceProps["onReady"];
}

export function TerminalWorkspaceCanvas({
  start_view, hidden, interactions_blocked, input_blocked, shortcuts_ready, task_workspace, live_grid_size, fitted_size, center_canvas,
  selected_session_key, focus_request, pane_picker, pane_termination, pane_management, attachment, renderer, controls_container, prefix_settings, on_view, on_pane_commands,
  on_command, on_promoted, on_dismiss, on_input, on_ready, on_live_output, on_focused_pane,
}: TerminalWorkspaceCanvasProps) {
  const { t } = useLocale();
  const { active, activeTask: active_task } = task_workspace;
  const { state } = attachment;
  const { session, phase, error_code, message: attachment_message } = state;
  const pane_hidden = !!start_view || (!!active && !(active_task?.definition.execution_mode === "interactive" && active_task.active_run));
  const interactions_enabled = !hidden && !interactions_blocked && !pane_hidden;
  const missing = missingAttachmentMessage(state, attachment.session_state);
  const ended_message = phase === "ended"
    ? attachment_message ?? t("shell.session_exited")
    : missing ? t(missing) : null;

  // Utility pages and noninteractive tasks hide the canvas without unmounting its
  // renderer, pane controls portal, or background attachments.
  return <section className="terminal-workspace" hidden={hidden}>
    {start_view}
    {active?.kind === "task" ? (
      <TaskDetail
        key={`${active.host_id}:${active.task_id}`}
        model={task_workspace}
        saved={task_workspace.activeSaved}
      />
    ) : null}
    <div className="terminal-pane" hidden={pane_hidden}>
      <SessionViewSurface
        fitted_size={fitted_size}
        center_canvas={center_canvas}
        controls_container={controls_container}
        prefix_settings={prefix_settings}
        shortcuts_enabled={interactions_enabled && shortcuts_ready}
        input_enabled={interactions_enabled && !input_blocked}
        input_blocked={input_blocked}
        pane_visible={!hidden && !pane_hidden}
        on_command={on_command}
        on_pane_commands={on_pane_commands}
        on_live_output={on_live_output}
        on_focused_pane={on_focused_pane}
        on_view={on_view}
        open_session_keys={attachment.session_keys}
        session={session}
        selected_session_key={selected_session_key}
        focus_request={pane_hidden ? null : focus_request}
        pane_picker={pane_picker}
        pane_termination={pane_termination}
        pane_management={pane_management}
        shell_state={state.shell_state}
        renderer={renderer}
        input_owned={state.input_lease.owned_by_client}
        input_control={state.input_lease.input_control}
        input_request={state.input_lease_request}
        input_feedback={state.message_kind === "input" ? attachment_message : null}
        on_toggle_input={attachment.toggleInputLease}
        on_promoted={on_promoted}
        on_select_terminal={attachment.replacePrimary}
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
      {!hidden && !pane_hidden && session && live_grid_size && (
        <TerminalGridIndicator
          key={JSON.stringify([sessionKey(session), session.view_id, state.attachment_id])}
          columns={live_grid_size.columns}
          rows={live_grid_size.rows}
        />
      )}
      {attachment.controllers}
    </div>
  </section>;
}
