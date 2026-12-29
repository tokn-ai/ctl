import type {
  ConnectionPhase,
  ConnectionTarget,
  SessionSummary,
} from "../../lib/types";
import { localizeCommand, type AppCommand, type CommandArguments, type LocalizedCommand, type PaneTarget, type ShortcutPlatform } from "./types";
import { formatter, message, translate, type Locale, type MessageValues } from "../i18n/messages";
import { sessionKey, targetKey, targetLabel } from "../targets/targets";
import { sessionHasEnded, terminationBlockReason } from "../sessions/sessionObservation";

import { COMMAND_IDS, NUMBERED_TAB_COMMAND_IDS } from "./commandIds";
import { defaultKeybindings } from "./keymap";
import type { ResizeControlStatus } from "../attachment/componentActions";
export { COMMAND_IDS } from "./commandIds";

interface TerminalCommandContext {
  targets: readonly ConnectionTarget[];
  /** Host-level availability can include an alternate to the target's method. */
  connectableHostKeys?: ReadonlySet<string>;
  isHostPaused?(target: ConnectionTarget): boolean;
  sessions: readonly SessionSummary[];
  tab_order: readonly string[];
  unseen_output_keys: ReadonlySet<string>;
  activeSessionKey: string | null;
  attachmentSessionKey: string | null;
  phase: ConnectionPhase;
  sessionPhase?: ConnectionPhase;
  inputOwned: boolean;
  resizeWithWindow: boolean;
  resizeControlStatus: ResizeControlStatus;
  listLoading: boolean;
  creating: boolean;
  newShellOpen: boolean;
  pendingCloseSessionKey: string | null;
  closingSessionKeys: ReadonlySet<string>;
  closingTabKeys: ReadonlySet<string>;
  terminalReady: boolean;
  tabLaunchSource: TabLaunchSource | null;
  focusedPane?: PaneTarget | null;
  sessionDirectory?(session: SessionSummary): string | undefined;
  daemonRestartConfirmationPending: boolean;
  restartingDaemon: boolean;
  shortcutPlatform: ShortcutPlatform;
}

/** A null source means the current tab is not a safe launch target. */
export type TabLaunchSource =
  | { kind: "empty" }
  | { kind: "current"; display: string }
  | { kind: "host"; origin: "live" | "saved"; tab_key: string; host: string }
  | { kind: "folder"; origin: "saved" | "ended"; display: string; session_key: string; host: string };

export interface NewShellRequest {
  target?: ConnectionTarget;
  directory?: string;
  after_tab_key?: string;
}

interface TerminalCommandActions {
  showPalette(): void;
  showAddHost(): void;
  showConnectHost(): void;
  showAddRoutedHost(): void;
  showAddExistingSession(target?: ConnectionTarget): void;
  forgetSession(session: SessionSummary): void;
  showNewShell(request: NewShellRequest): void;
  openShellTab(): void;
  refreshSessions(): void;
  selectSession(session: SessionSummary): void | Promise<void>;
  browseAdjacentTab(direction: -1 | 1, eligible?: ReadonlySet<string>): void;
  browseTabAt(index: number): void;
  closeTab(key: string): void | Promise<void>;
  requestCloseSession(session: SessionSummary): void;
  confirmCloseSession(session: SessionSummary): void | Promise<void>;
  toggleInput(): void;
  toggleResizeWithWindow(): void | Promise<void>;
  requestResizeControl(acquire: boolean): void | Promise<void>;
  reconnect(): void;
  focusTerminal(): void;
  requestDaemonRestart(): void;
  connectHost(target: ConnectionTarget): void;
  configureHost(target: ConnectionTarget): void;
  removeHost(target: ConnectionTarget): void | Promise<void>;
  managePortForwards(target: ConnectionTarget): void;
  saveWorkspace(): void | Promise<void>;
  configureKeybindings(): void;
  reloadKeybindings(): void | Promise<void>;
}

export function buildTerminalCommands(
  context: TerminalCommandContext,
  actions: TerminalCommandActions,
  locale: Locale = "en",
): AppCommand[] {
  const t = (id: string, values?: MessageValues) => translate(locale, id, values);
  const intl = formatter(locale);
  const activeSession =
    context.sessions.find(
      (session) => sessionKey(session) === context.activeSessionKey,
    ) ?? null;
  const closeConfirmationPending = context.pendingCloseSessionKey !== null;
  const closeSession = closeConfirmationPending
    ? (context.sessions.find(
        (session) => sessionKey(session) === context.pendingCloseSessionKey,
      ) ?? null)
    : activeSession;
  const sessionBusy = (key: string) =>
    context.closingSessionKeys.has(key) || context.closingTabKeys.has(key);
  const hasOtherTab = context.tab_order.length > 1 &&
    context.tab_order.some((key) => key !== context.activeSessionKey && !sessionBusy(key));
  const hasUnseenTab = context.tab_order.some((key) => context.unseen_output_keys.has(key) && !sessionBusy(key));
  const activeBusy = activeSession !== null && sessionBusy(sessionKey(activeSession));
  const activeAttachmentMatchesTab =
    activeSession !== null && !activeBusy &&
    sessionKey(activeSession) === context.attachmentSessionKey;
  const activeTabAttached =
    activeAttachmentMatchesTab && context.phase === "attached";
  const sessionPhase = context.sessionPhase ?? context.phase;
  const canReconnect =
    activeAttachmentMatchesTab &&
    (context.phase === "disconnected" || context.phase === "error" || context.phase === "retry_wait");
  const daemonRestartInteractionBlocked =
    context.daemonRestartConfirmationPending || context.restartingDaemon;
  const daemonRestartInteractionDisabledReason = context.restartingDaemon
    ? t("command.daemon_restarting")
    : t("command.confirm_daemon_restart");
  const sessionFor = (args: CommandArguments = {}) =>
    args.session_key === undefined
      ? activeSession
      : (context.sessions.find(
          (session) => sessionKey(session) === args.session_key,
        ) ?? null);
  // Shells and interactive tasks share a workspace tab order. An explicit
  // target that is gone or closing must never fall back to the active tab.
  function closableTab(args: CommandArguments = {}) {
    const key = args.tab_key ?? args.session_key ?? context.activeSessionKey;
    if (!key || daemonRestartInteractionBlocked || sessionBusy(key) || !context.tab_order.includes(key)) return null;
    return key;
  }
  const targetFor = (args: CommandArguments = {}) =>
    args.target_key === undefined
      ? (activeSession?.target ?? null)
      : (context.targets.find(
          (target) => targetKey(target) === args.target_key,
        ) ?? null);
  const canForward = (target: ConnectionTarget | null) =>
    target !== null && target.kind !== "local" && !daemonRestartInteractionBlocked;
  const canConnectHost = (target: ConnectionTarget | null) =>
    target?.kind === "ssh" && !daemonRestartInteractionBlocked &&
    (context.connectableHostKeys?.has(targetKey(target)) ?? !target.unavailable);
  const hasConnectableHost = context.targets.some(canConnectHost);
  function importRequest(args: CommandArguments = {}) {
    if (daemonRestartInteractionBlocked) return null;
    if (args.target_key === undefined) return {};
    const target = targetFor(args);
    if (!target || (target.kind === "ssh" && !canConnectHost(target))) return null;
    return { target };
  }
  const sessionAvailable = (session: SessionSummary | null): session is SessionSummary =>
    session !== null && !daemonRestartInteractionBlocked && !sessionBusy(sessionKey(session));
  const terminateReason = (session: SessionSummary) =>
    terminationBlockReason(session, context.isHostPaused?.(session.target));
  const canTerminate = (session: SessionSummary | null): session is SessionSummary =>
    sessionAvailable(session) && !terminateReason(session);
  const terminationTarget = (args?: CommandArguments) =>
    closeConfirmationPending ? closeSession : sessionFor(args);
  const shellOrRestartBlocked =
    context.creating || context.newShellOpen || daemonRestartInteractionBlocked;
  const source = context.tabLaunchSource;
  function shellRequest(args: CommandArguments = {}): NewShellRequest | null {
    if (shellOrRestartBlocked) return null;
    if (args.tab_key !== undefined) {
      if (args.session_key !== undefined || args.target_key !== undefined ||
          source?.kind !== "host" || args.tab_key !== source.tab_key || args.tab_key !== context.activeSessionKey ||
          !sessionAvailable(activeSession) || sessionHasEnded(activeSession)) return null;
      // A saved tab has no attachment. Never reuse a previous pane's path
      // or turn a stale request into a launch while the tab is changing.
      if (source.origin === "saved") {
        if (context.phase !== "idle" || context.attachmentSessionKey !== null || !context.tab_order.includes(args.tab_key)) return null;
        if (activeSession.target.kind === "ssh" && (!activeSession.target.remote_info?.remote_id || !canConnectHost(activeSession.target))) return null;
      } else if (!activeAttachmentMatchesTab) return null;
      return { target: activeSession.target, after_tab_key: args.tab_key };
    }
    if (args.session_key !== undefined) {
      const session = sessionFor(args);
      if (args.target_key !== undefined || !sessionAvailable(session)) return null;
      const directory = context.sessionDirectory?.(session);
      return directory ? { target: session.target, directory, after_tab_key: args.session_key } : null;
    }
    if (args.target_key === undefined) return {};
    const target = targetFor(args);
    return target && !(target.kind === "ssh" && target.unavailable) ? { target } : null;
  }

  // Only a live pane with a reported directory creates a shell immediately.
  // A saved path always goes through the same checks as the row's folder action.
  function tabDialog(): NewShellRequest | null {
    switch (source?.kind) {
      case "empty": return context.tab_order.length === 0 ? shellRequest() : null;
      case "host": return shellRequest({ tab_key: source.tab_key });
      case "folder": return source.session_key === context.activeSessionKey && context.tab_order.includes(source.session_key)
        ? shellRequest({ session_key: source.session_key }) : null;
      default: return null;
    }
  }
  const open_directly = source?.kind === "current" && activeAttachmentMatchesTab && !shellOrRestartBlocked;
  const tab_dialog = tabDialog();
  function canOpenTab({ pane }: CommandArguments = {}) {
    if (!pane) return open_directly || !!tab_dialog;
    // Right-click can move focus before that split reports its folder.
    // Never offer the previous split's path or fall back to a host chooser.
    const focused = context.focusedPane;
    if (!focused || pane.session_key !== context.activeSessionKey || pane.session_key !== focused.session_key ||
        pane.view_id !== focused.view_id || pane.terminal_id !== focused.terminal_id) return false;
    // A review action must never start a replacement shell immediately.
    return pane.ended ? !!tab_dialog && source?.kind === "folder" && source.origin === "ended" : open_directly;
  }
  const daemonRestartDisabledReason = context.restartingDaemon
    ? t("command.already_restarting")
    : context.daemonRestartConfirmationPending
      ? daemonRestartInteractionDisabledReason
      : context.creating
        ? t("command.wait_for_shell")
        : t("command.close_shell_dialog");

  const commands: LocalizedCommand[] = [
    {
      id: COMMAND_IDS.addExistingSession,
      category: message("command.category_session"),
      title: message("command.add_existing"),
      keywords: ["import", "discover", "known", "workspace"],
      enabled: !daemonRestartInteractionBlocked,
      isEnabled: (args) => !!importRequest(args),
      focusTerminalAfterRun: false,
      run: (args) => {
        const request = importRequest(args);
        if (request) actions.showAddExistingSession(request.target);
      },
    },
    {
      id: COMMAND_IDS.forgetSession,
      category: message("command.category_workspace"),
      title: message("command.forget_active"),
      detail: t(activeSession && sessionHasEnded(activeSession) ? "sidebar.remove_ended_hint" : "command.forget_detail"),
      keywords: ["forget", "remove"],
      enabled: sessionAvailable(activeSession),
      focusTerminalAfterRun: false,
      isEnabled: (args) => sessionAvailable(sessionFor(args)),
      run: (args) => {
        const session = sessionFor(args);
        if (sessionAvailable(session)) actions.forgetSession(session);
      },
    },
    {
      id: COMMAND_IDS.addHost,
      category: message("command.category_host"),
      title: message("command.add_host"),
      detail: t("command.add_host_detail"),
      keywords: ["remote", "ssh", "connect", "gateway", "route"],
      enabled: !daemonRestartInteractionBlocked,
      focusTerminalAfterRun: false,
      run: actions.showAddHost,
    },
    {
      id: COMMAND_IDS.addRoutedHost,
      category: message("command.category_host"),
      title: message("command.add_routed_host"),
      // Existing keybindings still open the unified host setup flow.
      visibleInPalette: false,
      keywords: ["remote", "ssh", "jump", "bastion", "gateway", "route"],
      enabled: !daemonRestartInteractionBlocked,
      focusTerminalAfterRun: false,
      run: actions.showAddRoutedHost,
    },
    {
      id: COMMAND_IDS.showPalette,
      category: message("command.category_view"),
      title: message("command.palette"),
      enabled: true,
      visibleInPalette: false,
      focusTerminalAfterRun: false,
      run: actions.showPalette,
    },
    {
      id: COMMAND_IDS.newShell,
      category: message("command.category_session"),
      title: message("command.new_shell"),
      keywords: ["create", "start"],
      enabled: !shellOrRestartBlocked,
      isEnabled: (args) => !!shellRequest(args),
      disabledReason: context.restartingDaemon
        ? t("command.daemon_restarting")
        : context.daemonRestartConfirmationPending
          ? t("command.confirm_daemon_restart")
          : context.creating
            ? t("command.shell_creating")
            : t("command.new_shell_open"),
      focusTerminalAfterRun: false,
      run: (args) => {
        const request = shellRequest(args);
        if (request) actions.showNewShell(request);
      },
    },
    {
      id: COMMAND_IDS.newTab,
      category: message("command.category_terminal"),
      title: message(tab_dialog ? "command.new_tab" : "command.new_tab_here"),
      detail: source?.kind === "folder" ? `${source.host} · ${source.display}`
        : source?.kind === "host" ? source.host
        : source?.kind === "current" ? source.display : undefined,
      keywords: ["shell", "terminal", "cwd", "folder"],
      enabled: canOpenTab(),
      isEnabled: canOpenTab,
      disabledReason: context.restartingDaemon
        ? t("command.daemon_restarting")
        : context.daemonRestartConfirmationPending
          ? t("command.confirm_daemon_restart")
          : context.creating
            ? t("command.tab_creating")
            : context.newShellOpen ? t("command.new_shell_open")
            : t(activeBusy ? "command.session_changing" : "command.working_dir_unknown"),
      focusTerminalAfterRun: false,
      run: (args) => {
        if (!canOpenTab(args)) return;
        if (open_directly) actions.openShellTab();
        else if (tab_dialog) actions.showNewShell(tab_dialog);
      },
    },
    {
      id: COMMAND_IDS.refreshSessions,
      category: message("command.category_session"),
      title: message("command.refresh_sessions"),
      keywords: ["reload"],
      enabled: !context.listLoading && !daemonRestartInteractionBlocked,
      disabledReason: daemonRestartInteractionBlocked
        ? daemonRestartInteractionDisabledReason
        : t("command.refresh_busy"),
      run: actions.refreshSessions,
    },
    {
      id: COMMAND_IDS.nextTab,
      allow_concurrent: true,
      category: message("command.category_terminal"),
      title: message("command.next_tab"),
      enabled: hasOtherTab && !daemonRestartInteractionBlocked,
      disabledReason: daemonRestartInteractionBlocked
        ? daemonRestartInteractionDisabledReason
        : t("command.no_other_tabs"),
      focusTerminalAfterRun: false,
      run: () => actions.browseAdjacentTab(1),
    },
    {
      id: COMMAND_IDS.nextUnseenTab,
      allow_concurrent: true,
      category: message("command.category_view"),
      title: message("command.next_unseen_tab"),
      keywords: ["tab", "activity", "unread", "background"],
      enabled: hasUnseenTab && !daemonRestartInteractionBlocked,
      disabledReason: daemonRestartInteractionBlocked
        ? daemonRestartInteractionDisabledReason
        : t("command.no_unseen_tabs"),
      focusTerminalAfterRun: false,
      run: () => actions.browseAdjacentTab(1, context.unseen_output_keys),
    },
    {
      id: COMMAND_IDS.previousTab,
      allow_concurrent: true,
      category: message("command.category_terminal"),
      title: message("command.previous_tab"),
      enabled: hasOtherTab && !daemonRestartInteractionBlocked,
      disabledReason: daemonRestartInteractionBlocked
        ? daemonRestartInteractionDisabledReason
        : t("command.no_other_tabs"),
      focusTerminalAfterRun: false,
      run: () => actions.browseAdjacentTab(-1),
    },
    ...NUMBERED_TAB_COMMAND_IDS.map((id, index): LocalizedCommand => ({
      id,
      allow_concurrent: true,
      category: message("command.category_view"),
      title: message("command.switch_to_tab_number", { number: index + 1 }),
      enabled: index < context.tab_order.length && !sessionBusy(context.tab_order[index]) && !daemonRestartInteractionBlocked,
      settingsOnly: index >= context.tab_order.length,
      // The palette already has a searchable switcher. Keep every position
      // available in shortcut settings, even with no matching tab open.
      visibleInPalette: false,
      focusTerminalAfterRun: false,
      run: () => actions.browseTabAt(index),
    })),
    {
      id: COMMAND_IDS.disconnect,
      // Closing may connect a neighboring tab after cleanup.
      // That connection must not block closing another tab.
      allow_concurrent: true,
      // finishTabClose moves focus only when the active tab changes.
      focusTerminalAfterRun: false,
      category: message("command.category_session"),
      title: message("shell.close_tab"),
      detail: activeSession?.name,
      keywords: ["detach", "disconnect"],
      enabled: !!closableTab(),
      disabledReason: daemonRestartInteractionBlocked
        ? daemonRestartInteractionDisabledReason
        : context.activeSessionKey
          ? t("command.cannot_close_tab")
          : t("command.no_active_session"),
      isEnabled: (args) => !!closableTab(args),
      run: (args) => {
        const key = closableTab(args);
        if (key) return actions.closeTab(key);
      },
    },
    {
      id: COMMAND_IDS.close,
      category: message("command.category_session"),
      title: closeConfirmationPending
        ? message("command.confirm_terminate")
        : message("command.terminate_active"),
      detail: closeSession?.name,
      keywords: ["exit", "kill", "terminate", "close"],
      enabled: canTerminate(closeSession),
      disabledReason: daemonRestartInteractionBlocked
        ? daemonRestartInteractionDisabledReason
        : closeSession
          ? t(terminateReason(closeSession) ?? "command.session_changing")
          : closeConfirmationPending
            ? t("command.confirmation_session_gone")
            : t("command.no_active_session"),
      focusTerminalAfterRun: false,
      isEnabled: (args) => canTerminate(terminationTarget(args)),
      run: (args) => {
        const session = terminationTarget(args);
        if (!canTerminate(session)) return;
        if (closeConfirmationPending) return actions.confirmCloseSession(session);
        actions.requestCloseSession(session);
      },
    },
    {
      id: COMMAND_IDS.toggleInput,
      category: message("command.category_terminal"),
      title: context.inputOwned ? message("command.release_input") : message("command.request_input"),
      keywords: ["lease", "ownership"],
      enabled: activeTabAttached && !daemonRestartInteractionBlocked,
      disabledReason: daemonRestartInteractionBlocked
        ? daemonRestartInteractionDisabledReason
        : t("command.attach_first"),
      run: actions.toggleInput,
    },
    {
      id: COMMAND_IDS.toggleResizeControl,
      category: message("command.category_terminal"),
      title: context.resizeControlStatus === "owned" ? message("command.release_resize") : message("command.take_resize"),
      detail: context.resizeControlStatus === "held_elsewhere" ? t("command.resize_held") : undefined,
      keywords: ["layout", "lease", "ownership", "panes", "zoom"],
      enabled: activeTabAttached && !daemonRestartInteractionBlocked &&
        context.resizeControlStatus !== "unavailable",
      disabledReason: daemonRestartInteractionBlocked ? daemonRestartInteractionDisabledReason
        : t("command.attach_first"),
      focusTerminalAfterRun: false,
      run: (args) => {
        if (args?.session_key !== undefined && args.session_key !== context.activeSessionKey) return;
        // A labeled menu action must never turn into its opposite after a lease update.
        const owned = context.resizeControlStatus === "owned";
        const acquire = args?.acquire_resize_control ?? !owned;
        if (acquire !== owned) return actions.requestResizeControl(acquire);
      },
    },
    {
      id: COMMAND_IDS.toggleResize,
      category: message("command.category_terminal"),
      title: context.resizeWithWindow
        ? message("command.stop_resize")
        : message("command.resize_with_window"),
      keywords: ["layout", "window", "automatic", "fixed"],
      enabled: activeTabAttached && !daemonRestartInteractionBlocked &&
        (context.resizeControlStatus === "owned" || context.resizeControlStatus === "available"),
      disabledReason: daemonRestartInteractionBlocked ? daemonRestartInteractionDisabledReason
        : context.resizeControlStatus === "held_elsewhere" ? t("command.resize_held") : t("command.attach_first"),
      focusTerminalAfterRun: false,
      run: actions.toggleResizeWithWindow,
    },
    {
      id: COMMAND_IDS.reconnect,
      category: message("command.category_terminal"),
      title: message("command.reconnect_active"),
      detail: activeSession?.name,
      enabled: canReconnect && !daemonRestartInteractionBlocked,
      disabledReason: daemonRestartInteractionBlocked
        ? daemonRestartInteractionDisabledReason
        : activeSession
          ? t("command.active_not_disconnected")
          : t("command.no_active_session"),
      run: actions.reconnect,
    },
    {
      id: COMMAND_IDS.focus,
      category: message("command.category_terminal"),
      title: message("command.focus_terminal"),
      enabled: context.terminalReady,
      disabledReason: t("command.renderer_not_ready"),
      focusTerminalAfterRun: false,
      run: actions.focusTerminal,
    },
    {
      id: COMMAND_IDS.restartDaemon,
      category: message("command.category_daemon"),
      title: message("command.restart_daemon"),
      detail:
        t("command.restart_daemon_detail"),
      keywords: ["daemon", "restart", "protocol", "version", "recover"],
      enabled: !shellOrRestartBlocked,
      disabledReason: daemonRestartDisabledReason,
      keepPaletteOpen: false,
      focusTerminalAfterRun: false,
      run: actions.requestDaemonRestart,
    },
  ];

  commands.push(
    {
      id: COMMAND_IDS.configureHost,
      category: message("command.category_host"),
      title: message("command.host_settings"),
      detail: t("command.host_settings_detail"),
      keywords: ["connection", "method", "preferred", "gateway", "rename"],
      enabled: targetFor()?.kind === "ssh" && !daemonRestartInteractionBlocked,
      isEnabled: (args) => targetFor(args)?.kind === "ssh" && !daemonRestartInteractionBlocked,
      focusTerminalAfterRun: false,
      run: (args) => {
        const target = targetFor(args);
        if (target?.kind === "ssh") actions.configureHost(target);
      },
    },
    {
      id: COMMAND_IDS.selectSession,
      focusTerminalAfterRun: false,
      allow_concurrent: true,
      category: message("command.category_session"),
      title: activeSession && context.isHostPaused?.(activeSession.target)
        ? message("command.show_saved_session") : message("command.connect_active"),
      enabled: sessionAvailable(activeSession),
      isEnabled: (args) => sessionAvailable(sessionFor(args)),
      run: (args) => {
        const session = sessionFor(args);
        if (sessionAvailable(session)) return actions.selectSession(session);
      },
    },
    {
      id: COMMAND_IDS.connectHost,
      category: message("command.category_host"),
      title: message("command.connect_host"),
      detail: t("command.connect_host_detail"),
      keywords: ["ssh", "remote", "alias"],
      enabled: hasConnectableHost,
      disabledReason: daemonRestartInteractionBlocked
        ? daemonRestartInteractionDisabledReason
        : t("command.no_ssh_hosts"),
      isEnabled: (args) => args.target_key === undefined
        ? hasConnectableHost
        : canConnectHost(targetFor(args)),
      focusTerminalAfterRun: false,
      run: (args) => {
        if (args?.target_key === undefined) {
          if (hasConnectableHost) actions.showConnectHost();
          return;
        }
        const target = targetFor(args);
        if (target && canConnectHost(target)) actions.connectHost(target);
      },
    },
    {
      id: COMMAND_IDS.removeHost,
      category: message("command.category_host"),
      title: message("command.remove_active_host"),
      detail: t("command.remove_active_host_detail"),
      enabled: targetFor()?.kind === "ssh" && !daemonRestartInteractionBlocked,
      isEnabled: (args) =>
        targetFor(args)?.kind === "ssh" && !daemonRestartInteractionBlocked,
      focusTerminalAfterRun: false,
      run: (args) => {
        const target = targetFor(args);
        if (target) return actions.removeHost(target);
      },
    },
    {
      id: COMMAND_IDS.managePortForwards,
      category: message("command.category_host"),
      title: message("command.manage_ports"),
      keywords: ["ssh", "wsl", "local", "tunnel", "forward"],
      enabled: canForward(targetFor()),
      isEnabled: (args) => canForward(targetFor(args)),
      focusTerminalAfterRun: false,
      run: (args) => {
        const target = targetFor(args);
        if (target && canForward(target)) actions.managePortForwards(target);
      },
    },
    {
      id: COMMAND_IDS.saveWorkspace,
      category: message("command.category_workspace"),
      title: message("command.retry_workspace"),
      enabled: !daemonRestartInteractionBlocked,
      run: actions.saveWorkspace,
    },
    {
      id: COMMAND_IDS.configureKeybindings,
      category: message("command.category_settings"),
      title: message("command.configure_shortcuts"),
      keywords: ["keybindings", "keys", "settings"],
      enabled: true,
      focusTerminalAfterRun: false,
      run: actions.configureKeybindings,
    },
    {
      id: COMMAND_IDS.reloadKeybindings,
      category: message("command.category_settings"),
      title: message("command.reload_shortcuts"),
      enabled: true,
      run: actions.reloadKeybindings,
    },
  );

  for (const session of context.sessions) {
    const identity = sessionKey(session);
    const selected = identity === context.activeSessionKey;
    const matchesAttachment = identity === context.attachmentSessionKey;
    const attaching =
      matchesAttachment &&
      (sessionPhase === "connecting" || sessionPhase === "reconnecting");
    const sessionAttached = matchesAttachment && sessionPhase === "attached";
    const ended = matchesAttachment && sessionPhase === "ended";
    // A surviving split owns its own reconnect action. Retrying the primary
    // here cannot recover that stream.
    const interruptedSplit = matchesAttachment && context.phase === "ended" && sessionPhase === "disconnected";
    const paused = context.isHostPaused?.(session.target);
    const retryable = selected && !paused && !attaching && !sessionAttached && !ended && !interruptedSplit;
    const title = retryable
      ? matchesAttachment
        ? message("command.reconnect_session", { v1: session.name })
        : message("command.attach_session", { v1: session.name })
      : message("command.switch_session", { v1: session.name });
    const detail = !selected
      ? `${targetLabel(session.target, locale)} · ${intl.formatNumber(session.terminal_size.columns)}×${intl.formatNumber(session.terminal_size.rows)} · ${t(`command.session_status_${session.status}`)}`
      : interruptedSplit ? t("attachment_phase.disconnected")
      : attaching ? t("command.attaching")
      : sessionAttached ? t("command.current_session")
      : ended ? t("command.ended_session")
      : t("command.retry_attachment");
    commands.push({
      id: sessionSwitchCommandId(session),
      focusTerminalAfterRun: false,
      allow_concurrent: true,
      category: message("command.category_session"),
      title,
      detail: paused ? `${targetLabel(session.target, locale)} · ${t("host_state.manual")}` : detail,
      keywords: [paused ? "offline" : "attach", session.name],
      enabled: sessionAvailable(session) && (!selected || retryable),
      disabledReason: daemonRestartInteractionBlocked
        ? daemonRestartInteractionDisabledReason
        : paused && selected ? t("host_state.manual_hint")
        : sessionBusy(identity)
          ? t(context.closingTabKeys.has(identity) ? "command.session_changing" : "command.session_closing")
          : attaching
            ? t("command.session_attaching")
            : sessionAttached || interruptedSplit
              ? t("command.session_active")
              : t("command.session_ended"),
      run: () => {
        if (sessionAvailable(session)) return actions.selectSession(session);
      },
    });
  }

  const defaults = defaultKeybindings(context.shortcutPlatform);
  return commands.map((command) => ({
    ...localizeCommand(locale, command),
    keybinding: defaults.get(command.id),
  }));
}

export function sessionSwitchCommandId(session: SessionSummary): string {
  return `session.switch.${encodeURIComponent(sessionKey(session))}`;
}
