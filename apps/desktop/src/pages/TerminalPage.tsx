import { useFilePreview } from "../features/files/FilePreview";
import { WorkspaceSidebar } from "../components/workspace/WorkspaceSidebar";
import { AboutPage } from "./AboutPage";
import { CredentialsPage } from "./CredentialsPage";
import { credentialTargets } from "../features/credentials/credentialTargets";
import { useComponentActionEvents } from "../features/about/useComponentActionEvents";
import { componentResetMatches } from "../features/attachment/componentActions";
import { useTaskWorkspace } from "../features/tasks/useTaskWorkspace";
import { interactiveSessionId, managedTaskFor } from "../features/tasks/taskModel";
import { TaskSidebar } from "../components/tasks/TaskSidebar";
import { TaskEditor } from "../components/tasks/TaskEditor";
import { workspaceTabKey } from "../features/workspace/workspaceModel";
import {
  captureClosedWorkspaceTabs, nextClosedTab, reopenableTabs,
  workspaceTabOrder, type ClosedWorkspaceTab, type ReopenableTab,
} from "../features/workspace/workspaceTabs";
import { usePendingTabCloses } from "../features/workspace/usePendingTabCloses";
import "../components/tasks/tasks.css";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { QuickInput } from "../components/commands/QuickInput";
import { HostSettingsDialog } from "../components/sessions/HostSettingsDialog";
import { UpdateComponentsDialog } from "../components/components/UpdateComponentsDialog";
import type { ComponentUpdateContext } from "../lib/types";
import { SshHostFlow } from "../components/sessions/SshHostFlow";
import { ConnectHostFlow } from "../components/sessions/ConnectHostFlow";
import { PortPanel, type PortSelection } from "../components/portForwarding/PortPanel";
import { PortForwardingSidebar } from "../components/portForwarding/PortForwardingSidebar";
import { AddExistingSessionFlow } from "../components/sessions/AddExistingSessionFlow";
import { NewShellFlow } from "../components/sessions/NewShellFlow";
import { RenameSessionDialog } from "../components/sessions/RenameSessionDialog";
import { SessionActionDialog, type SessionAction } from "../components/sessions/SessionActionDialog";
import { HostPicker, type HostSelection } from "../components/sessions/HostPicker";
import { useWorkspace } from "../features/workspace/useWorkspace";
import { rememberAttachedTabs, useWorkspaceConnections } from "../features/workspace/useWorkspaceConnections";
import { useHostConnections } from "../features/workspace/useHostConnections";
import { usePortControls } from "../features/portForwarding/usePortControls";
import { usePortForwarding } from "../features/portForwarding/usePortForwarding";
import { useVpn } from "../features/vpn/useVpn";
import { vpnActivity, vpnLocalState, vpnRouteReady } from "../features/vpn/status";
import { VpnSidebar } from "../components/vpn/VpnSidebar";
import {
  recoverRemoteHost,
  remapStateKeys,
  sameSshEndpoint,
} from "../features/workspace/remoteRecovery";
import { connectionMethodOptions, connectionSettings, expectedHostIdentity, hostFromTarget, hostTarget, isVirtualHost, projectedHostId, tailscaleHostId, promoteHost, updateHostColor, updateHostSettings, workspaceSidebarTargets } from "../features/workspace/workspaceModel";
import { hostRouteSnapshots, removableHostCredentials } from "../features/workspace/hostCredentials";
import { isHostRouteStep } from "../features/workspace/sshRoute";
import { CommandPalette } from "../components/commands/CommandPalette";
import { ArchiveBrowser } from "../components/sessions/ArchiveBrowser";
import { SessionSidebar } from "../components/sessions/SessionSidebar";
import type { SessionListHandle } from "../components/sessions/SessionListFrame";
import type { MenuAction } from "../components/ui/ActionMenu";
import { directoryDraftKey, isLocalWslFolder, sessionFolder, shellFolders } from "../features/sessions/shellFolders";
import { useSidebarOrder } from "../features/sessions/sidebarOrder";
import { StatusBar } from "../components/status/StatusBar";
import type { ControlPopoverHandle } from "../components/ui/ControlPopover";
import { TerminalStatisticsProvider } from "../features/statistics/TerminalStatisticsContext";
import { TerminalAppearanceProvider, useTerminalTextSize } from "../features/terminal/TerminalAppearanceContext";
import { useViewportModes, viewportMode, type ViewportMode } from "../features/terminal/useViewportModes";
import { useGridFit } from "../features/terminal/useGridFit";
import { NotificationBell, Notifications } from "../components/notifications/Notifications";
import { NotificationStore } from "../features/notifications/NotificationStore";
import { NotificationProvider, useNotificationEnvironment } from "../features/notifications/NotificationContext";
import { useWorkbenchNotifications } from "../features/notifications/useWorkbenchNotifications";
import { useHostConnectionNotifications } from "../features/notifications/useHostConnectionNotifications";
import { InlineFeedback } from "../components/feedback/InlineFeedback";
import { WorkspaceTabs } from "../components/tabs/WorkspaceTabs";
import { focusSelectedTabTitle } from "../components/tabs/TabViewport";
import { WorkspaceTabActions } from "../components/tabs/WorkspaceTabActions";
import { Icon } from "../components/ui/Icon";
import { useDeferredFocus } from "../components/ui/controlFocus";
import { RecentTabSwitcher } from "../components/tabs/RecentTabSwitcher";
import { usePaneUndo } from "../components/terminal/usePaneUndo";
import { TerminalWorkspaceCanvas } from "../components/terminal/TerminalWorkspaceCanvas";
import type { PaneTermination } from "../components/terminal/PaneTerminationDialog";
import type { FocusedPane } from "../features/terminal/useFocusedPane";
import { EmptyWorkspace } from "../components/terminal/EmptyWorkspace";
import { SavedSession } from "../components/terminal/SavedSession";
import { terminalTabStatus } from "../features/tabs/terminalTabStatus";
import { TerminalControls } from "../components/terminal/TerminalControls";
import { useResizeControl, useResizeWithWindow } from "../features/attachment/useResizeControl";
import { isRetainedPane, tabCloseSource } from "../features/attachment/attachmentState";
import { useSessionAttachments } from "../features/attachment/useSessionAttachments";
import { ManualReconnectProvider, useManualReconnectHandler } from "../features/attachment/ManualReconnect";
import { restartFailurePreservesLocalState } from "../features/daemon/restartFailurePolicy";
import {
  detectShortcutPlatform,
  formatKeybinding,
} from "../features/commands/keybindings";
import {
  buildTerminalCommands,
  COMMAND_IDS,
  type NewShellRequest,
  type TabLaunchSource,
} from "../features/commands/terminalCommands";
import { INTERNAL_COMMAND_IDS } from "../features/commands/commandIds";
import { localizeCommand, type AppCommand, type CommandArguments, type LocalizedCommand } from "../features/commands/types";
import { useLocale } from "../features/i18n/LocaleContext";
import { LocalizedError, message, textSignature, type DisplayText } from "../features/i18n/messages";
import { CommandDispatcher } from "../features/commands/CommandDispatcher";
import { CommandProvider } from "../features/commands/CommandContext";
import { CommandBindings } from "../features/commands/CommandBindings";
import { useKeybindings } from "../features/commands/useKeybindings";
import { KeybindingsFlow } from "../components/commands/KeybindingsFlow";
import {
  forgetShellState,
  mergeShellStateInspections,
  retainShellStates,
} from "../features/shell/shellStateCache";
import {
  SessionListRefreshGuard,
  removeSession,
  updateSessionName,
} from "../features/sessions/sessionListState";
import { mergeSessionObservation, sessionHasEnded, sessionNeedsConnection, terminationBlockReason } from "../features/sessions/sessionObservation";
import { useSessionAttachmentObservations } from "../features/sessions/useSessionAttachmentObservations";
import { tabShellPresentation } from "../features/tabs/tabShellPresentation";
import { useSessionLayouts } from "../features/sessions/useSessionLayouts";
import { XtermRenderer } from "../features/terminal/XtermRenderer";
import type { PaneFocusRequest } from "../features/terminal/terminalLocation";
import {
  adjacentTabKey,
  reconcileTerminalTabs,
  reorderTab,
  tabCloseTargets,
  tabMovePlacement,
  type TabCloseScope,
  type TabPlacement,
} from "../features/tabs/tabState";
import { buildRecentTabs, rememberRecentTab } from "../features/tabs/recentTabs";
import { TabActivityContext, TabActivityStore, type PaneUpdate } from "../features/terminal/TabActivityContext";
import { useUnseenTabOutput } from "../features/tabs/useUnseenTabOutput";
import {
  compactTerminalTitleParts,
  formatTerminalTitle,
} from "../features/tabs/terminalTitle";
import {
  sameSession,
  sameTarget,
  sessionKey,
  supportsComponentUpdate,
  targetKey,
  targetKeyFromSessionKey,
  targetLabel,
} from "../features/targets/targets";
import { useWindowTitle } from "../features/window/useWindowTitle";
import { errorCode, errorDetails, localizedErrorText, type ErrorDetails } from "../lib/errors";
import { displayWorkingDirectory } from "../lib/shellState";
import { readPreference, savePreference } from "../lib/displayPreferences";
import { directoryField } from "../components/status/statusItems";
import { useStatusCopy } from "../components/status/useStatusCopy";
import {
  sessionCache,
  createSession,
  renameSession,
  disconnectSshHost,
  killSession,
  inspectKnownSessions,
  probeSshHost,
  cancelSshProbe,
  restartLocalDaemon,
  forgetSshCredentials,
  sshConnectionStatus,
  executeComponentAction,
} from "../lib/tauri";
import type {
  ConnectionTarget,
  ManagedTask,
  RemoteIdentity,
  SessionArchiveMode,
  SessionSummary,
  ShellStateSummary,
  TaskTab,
  TerminalSize,
  SshConnectionTarget,
  WorkspaceSshGateway,
  WorkspaceHost,
  WindowsShell,
  WorkspaceConnectionMethod,
  ComponentActionPreflight,
} from "../lib/types";

interface SessionConfirmation {
  action: SessionAction;
  session_key: string;
}

interface MethodDraft {
  host_id: string | null;
  host_name: string;
  method_id: string | null;
  method_name: string;
  initial_target?: SshConnectionTarget;
  default_target?: SshConnectionTarget;
}

interface HostFlow {
  target: SshConnectionTarget;
  picker_choice?: HostSelection;
  selected_method_id?: string;
  resume_session_key?: string;
  update_required?: boolean;
  manual_reconnect_id?: number;
}

function measuredSize(renderer: XtermRenderer | null): TerminalSize {
  const proposed = renderer?.proposeDimensions();
  return {
    columns: proposed?.columns ?? 80,
    rows: proposed?.rows ?? 24,
    pixel_width: null,
    pixel_height: null,
  };
}

async function verifyHostConnectionStatus(target: SshConnectionTarget): Promise<void> {
  let connection;
  try {
    connection = await sshConnectionStatus(target);
  } catch (failure) {
    // Platforms without the Unix broker still support verified batch SSH.
    if (errorCode(failure) === "ssh_broker_unsupported") return;
    throw failure;
  }
  if (connection.manually_disconnected) {
    throw new LocalizedError("shell.host_disconnected");
  }
  if (!connection.connected) {
    throw new LocalizedError("shell.ssh_ended");
  }
}

export function TerminalPage() {
  const [notifications] = useState(() => new NotificationStore());
  const [activity] = useState(() => new TabActivityStore());
  return (
    <NotificationProvider store={notifications}>
      <ManualReconnectProvider>
        <TerminalStatisticsProvider>
          <TerminalAppearanceProvider>
            <TabActivityContext value={activity}>
              <TerminalWorkbench activity={activity} />
            </TabActivityContext>
          </TerminalAppearanceProvider>
        </TerminalStatisticsProvider>
      </ManualReconnectProvider>
    </NotificationProvider>
  );
}

const sidebar_hidden_key = "ctmux.desktop.sidebar_hidden";

function TerminalWorkbench({ activity }: { activity: TabActivityStore }) {
  const { t, locale, formatText } = useLocale();
  const { adjust: adjustTextSize } = useTerminalTextSize();
  const preview_focused = useFilePreview()?.focused ?? false;
  const { store: notifications, attachments: attachmentNotifications } = useNotificationEnvironment()!;
  const notifyFailure = useCallback((title: DisplayText, source: DisplayText, failure: unknown, detail?: DisplayText, operation_id?: string) => {
    if (errorCode(failure) === "attachment_cancelled") return;
    const key = operation_id ?? JSON.stringify([textSignature(source), textSignature(title)]);
    notifications.notify(`operation:${key}`, { severity: "error", title, source, message: detail ?? localizedErrorText(failure) });
  }, [notifications]);
  const workspace = useWorkspace();
  const sidebarOrder = useSidebarOrder();
  const { insertAfter } = sidebarOrder;
  const {
    targets,
    setTargets,
    sessions,
    setSessions,
    tabs,
    setTabs,
    active_tab_key: activeTabKey,
    setActiveTabKey,
    shell_states: sessionShellStates,
    setShellStates: setSessionShellStates,
    persist: persistWorkspace,
  } = workspace;
  const [sidebar_visible, setSidebarVisible] = useState(() => readPreference(sidebar_hidden_key) !== "true");
  const [focus_requested, setFocusRequested] = useState(false);
  const [pane_controls_host, setPaneControlsHost] = useState<HTMLDivElement | null>(null);
  const [renderer, setRenderer] = useState<XtermRenderer | null>(null);
  const [shortcutPlatform] = useState(detectShortcutPlatform);
  const keybindings = useKeybindings(shortcutPlatform);
  const [keybindingsOpen, setKeybindingsOpen] = useState(false);
  const [dispatcher] = useState(() => new CommandDispatcher());
  const [pane_commands, setPaneCommands] = useState<AppCommand[]>([]);
  const [pane_focus_request, setPaneFocusRequest] = useState<PaneFocusRequest | null>(null);
  const [utility_page, setUtilityPage] = useState<"about" | "credentials" | null>(null);
  const open_tab_keys = useMemo(() => new Set([
    ...tabs.map(sessionKey), ...workspace.task_tabs.map(workspaceTabKey),
  ]), [tabs, workspace.task_tabs]);
  const pinned_tab_keys = useMemo(() => new Set(workspace.pinned_tab_keys), [workspace.pinned_tab_keys]);
  const { unseen_output_keys: unseen_tabs, markUnseenOutput } = useUnseenTabOutput(open_tab_keys, utility_page ? null : activeTabKey);
  const interactive_task_tab_keys_ref = useRef<ReadonlyMap<string, string>>(new Map());
  useLayoutEffect(() => activity.retain(open_tab_keys), [activity, open_tab_keys]);
  const onTerminalOutput = useCallback((key: string, update?: PaneUpdate) => {
    const tab_key = interactive_task_tab_keys_ref.current.get(key) ?? key;
    if (update?.activity !== undefined) activity.update(tab_key, update.pane, update.activity);
    markUnseenOutput(tab_key, update);
  }, [activity, markUnseenOutput]);
  const viewport = useViewportModes();
  const attachment = useSessionAttachments(renderer, onTerminalOutput, (key) => !viewport.modes.has(key));
  const attachmentRef = useRef(attachment);
  attachmentRef.current = attachment;
  const resize_control_status = useResizeControl(attachment.state.session,
    attachment.state.phase === "attached" ? attachment.state.layout_lease : null);
  const resize_with_window = useResizeWithWindow(attachment.state.session, attachment.state.resize_with_window);
  const resize_display_state = { ...attachment.state, resize_with_window,
    layout_lease: { held: resize_control_status === "owned" || resize_control_status === "held_elsewhere", owned_by_client: resize_control_status === "owned" } };
  const browsed_task_key = useRef<string | null>(null);
  const taskWorkspace = useTaskWorkspace(
    workspace,
    async (session) => {
      // An interactive task can finish inspecting its local shell after the
      // user has already started moving through the tab strip.
      if (browsed_task_key.current && browsed_task_key.current === workspace.viewRef.current.active_tab_key) {
        if (!attachment.selectExisting(sessionKey(session)))
          await attachment.connect(session, { resize_with_window: true, focus_on_connect: false });
        return;
      }
      await attachment.connect(session, { resize_with_window: true });
    },
    attachment.detach,
    (key) => finishTabClose([key]),
  );
  const taskWorkspaceRef = useRef(taskWorkspace);
  taskWorkspaceRef.current = taskWorkspace;
  const managed_session_ids = useMemo(
    () => new Set(taskWorkspace.tasks.flatMap((task) => interactiveSessionId(task) ?? [])),
    [taskWorkspace.tasks],
  );
  const interactive_task_tab_keys = useMemo(() => {
    const tab_keys = new Map<string, string>();
    for (const tab of workspace.task_tabs) {
      const task = managedTaskFor(taskWorkspace.tasks, tab);
      const session_id = task && interactiveSessionId(task);
      if (session_id) {
        tab_keys.set(sessionKey({ target: { kind: "local" }, session_id }), workspaceTabKey(tab));
      }
    }
    return tab_keys;
  }, [workspace.task_tabs, taskWorkspace.tasks]);
  useLayoutEffect(() => {
    interactive_task_tab_keys_ref.current = interactive_task_tab_keys;
  }, [interactive_task_tab_keys]);
  const open_session_keys = useMemo(() => new Set([
    ...tabs.map(sessionKey), ...interactive_task_tab_keys.keys(),
  ]), [tabs, interactive_task_tab_keys]);
  // Interactive task session IDs arrive after the saved tabs.
  const tab_sessions_ready = workspace.ready && !workspace.closing && (!workspace.task_tabs.length || taskWorkspace.hasLoaded);
  useEffect(() => {
    if (tab_sessions_ready) viewport.retain(open_session_keys);
  }, [tab_sessions_ready, open_session_keys, viewport.retain]);
  useEffect(() => {
    attachment.retainSessions(open_session_keys);
    renderer?.retainSessions(open_session_keys);
  }, [renderer, open_session_keys, attachment.retainSessions]);
  const [focused_pane, setFocusedPane] = useState<FocusedPane | null>(null);
  const { sshConfigHosts, sshConfigWarning, tailscaleDevices, tailscaleWarnings } = workspace;
  const discoveryWarning = [sshConfigWarning, ...tailscaleWarnings.map(formatText)].filter(Boolean).join("\n") || null;
  const [targetErrors, setTargetErrors] = useState<ReadonlyMap<string, ErrorDetails>>(
    () => new Map(),
  );
  const [tabShellStates, setTabShellStates] = useState<
    ReadonlyMap<string, ShellStateSummary>
  >(() => new Map());
  const [loading, setLoading] = useState(false);
  const [listError, setListError] = useState<DisplayText | null>(null);
  const [creating, setCreating] = useState(false);
  const [new_shell, setNewShell] = useState<NewShellRequest | null>(null);
  const newShellOpen = new_shell !== null;
  const [component_update_context, setComponentUpdateContext] = useState<ComponentUpdateContext | null>(null);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const session_details = useRef<ControlPopoverHandle>(null);
  const session_list = useRef<SessionListHandle>(null);
  const [recent_tabs_open, setRecentTabsOpen] = useState(false);
  const [pane_picker_origin, setPanePickerOrigin] = useState<string | null>(null);
  const [pane_termination, setPaneTermination] = useState<PaneTermination | null>(null);
  const [recent_tab_keys, setRecentTabKeys] = useState<readonly string[]>([]);
  const [archives_open, setArchivesOpen] = useState(false);
  const quick_navigation_origin = useRef<HTMLElement | null>(null);
  const { schedule: deferFocus, cancel: cancelDeferredFocus } = useDeferredFocus();
  const deferTerminalFocus = useCallback(() => deferFocus(() => renderer?.focus()), [deferFocus, renderer]);
  const pane_prompt_open = pane_picker_origin !== null || pane_termination !== null;
  const quick_navigation_open = paletteOpen || recent_tabs_open || pane_prompt_open;
  const [session_import, setSessionImport] = useState<{ target?: ConnectionTarget } | null>(null);
  const [pending_rename, setPendingRename] = useState<SessionSummary | null>(null);
  const renaming_ref = useRef(false);
  const [hostFlow, publishHostFlow] = useState<HostFlow | null>(null);
  const hostFlowRef = useRef<HostFlow | null>(null);
  const setHostFlow = useCallback((flow: HostFlow | null) => {
    hostFlowRef.current = flow;
    publishHostFlow(flow);
  }, []);
  const nextManualReconnectId = useRef(0);
  const manualReconnectFlow = useRef<{
    id: number;
    signal: AbortSignal;
    finish(connected: boolean): void;
  } | null>(null);
  const [addHostOpen, setAddHostOpen] = useState(false);
  const openAddHost = () => {
    if (!paletteOpen) rememberQuickNavigationOrigin();
    void workspace.refreshHostDiscovery();
    setAddHostOpen(true);
  };
  const [connectPicker, setConnectPicker] = useState<{ previous?: HostSelection } | null>(null);
  const [methodNameOpen, setMethodNameOpen] = useState(false);
  const [methodDraft, setMethodDraft] = useState<MethodDraft | null>(null);
  const [hostSettingsId, setHostSettingsId] = useState<string | null>(null);
  const [portSelection, setPortSelection] = useState<PortSelection | null>(null);
  const [returnToPorts, setReturnToPorts] = useState<{ selection: PortSelection; update: boolean } | null>(null);
  const hostVerificationRef = useRef(new Map<string, Promise<ConnectionTarget>>());
  const [
    daemonRestartConfirmationPending,
    setDaemonRestartConfirmationPending,
  ] = useState(false);
  const [restartingDaemon, setRestartingDaemon] = useState(false);
  const [about_dialog_open, setAboutDialogOpen] = useState(false);
  const [credentials_dialog_open, setCredentialsDialogOpen] = useState(false);
  useEffect(() => {
    setUtilityPage(null);
    if (browsed_task_key.current !== activeTabKey) browsed_task_key.current = null;
    setPaneFocusRequest((request) => request?.session_key === activeTabKey ? request : null);
  }, [activeTabKey]);
  useEffect(() => {
    const open_keys = new Set(workspace.tab_order);
    setRecentTabKeys((keys) => {
      const retained = keys.every((key) => open_keys.has(key))
        ? keys : keys.filter((key) => open_keys.has(key));
      return rememberRecentTab(retained, activeTabKey && open_keys.has(activeTabKey) ? activeTabKey : null);
    });
  }, [activeTabKey, workspace.tab_order]);
  const [confirmation, setConfirmation] = useState<SessionConfirmation | null>(null);
  const confirmation_ref = useRef<SessionConfirmation | null>(null);
  const [closingSessionKeys, setClosingSessionKeys] = useState<
    ReadonlySet<string>
  >(new Set());
  const { closingTabKeys, isClosingTab, hasPendingTabCloses, reserveTabs, cancelTabCloses } = usePendingTabCloses();
  const closingSessionKeysRef = useRef(new Set<string>());
  const pending_tab_keys = new Set([...closingTabKeys, ...closingSessionKeys]);
  // Keep output markers in the underlying set until a close actually succeeds.
  const unseen_output_keys = pending_tab_keys.size
    ? new Set([...unseen_tabs].filter((key) => !pending_tab_keys.has(key))) : unseen_tabs;
  // Native shortcuts can arrive before a pending close reaches the next render.
  function canSelectTab(key: string) {
    return !isClosingTab(key) && !closingSessionKeysRef.current.has(key);
  }
  const refreshGuardRef = useRef(new SessionListRefreshGuard());
  const sessionsRef = useRef<SessionSummary[]>([]);
  const tabsRef = useRef<SessionSummary[]>([]);
  const activeTabKeyRef = useRef<string | null>(null);
  sessionsRef.current = sessions;
  tabsRef.current = tabs;
  activeTabKeyRef.current = activeTabKey;
  const pendingCreation = useRef<{ target: ConnectionTarget; navigated: boolean } | null>(null);
  useLayoutEffect(() => {
    // Returning to the source is also a deliberate selection.
    if (pendingCreation.current) pendingCreation.current.navigated = true;
  }, [activeTabKey, utility_page]);
  const daemonRestartConfirmationRef = useRef(false);
  const restartingDaemonRef = useRef(false);
  const daemonEpochRef = useRef(0);
  useWorkbenchNotifications(notifications, {
    workspace_error: workspace.save_error,
    keybindings_error: keybindings.error,
    storage_error: attachment.storage_error,
    window_error: workspace.save_error ? null : workspace.close_error,
    tasks: taskWorkspace.tasks,
    tasks_loaded: taskWorkspace.hasLoaded,
  });
  const captureDaemonOperation = useCallback((target: ConnectionTarget) => {
    const epoch = daemonEpochRef.current;
    return () => target.kind !== "local" || epoch === daemonEpochRef.current;
  }, []);
  const updatePortForwards = useCallback(
    (
      update: (
        current: typeof workspace.port_forwards,
      ) => typeof workspace.port_forwards,
    ) => workspace.update("port_forwards", update),
    [workspace.update],
  );
  const portForwarding = usePortForwarding(
    workspace.ready && !workspace.closing,
    targets,
    workspace.port_forwards,
    updatePortForwards,
    workspace.startupRoutes,
    workspace.viewRef,
    workspace.preferenceScope,
  );
  const portsVisible = workspace.ready && !workspace.closing && sidebar_visible && !focus_requested && workspace.sidebar_view === "ports";
  useEffect(() => {
    if (portsVisible) void portForwarding.refreshAll();
  }, [portsVisible, portForwarding.refreshAll]);
  const sidebarTargets = workspaceSidebarTargets(workspace);
  const [vpn_reveal, setVpnReveal] = useState<{ connection_id: string } | null>(null);
  const vpn = useVpn(workspace.ready && !workspace.closing,
    sidebar_visible && !focus_requested && workspace.sidebar_view === "vpn");
  const vpn_activity = vpnActivity(vpn.statuses, vpn.uncertain_ids, vpn.discovery_warnings);
  // Re-read peers on lease changes, without polling every container for a
  // full peer list at the sidebar's status refresh frequency.
  const tailnets = JSON.stringify(vpn.statuses.flatMap((status) =>
    status.provider === "tailscale" && vpnLocalState(status) === "connected" && vpnRouteReady(status)
      && vpn.connections.some((profile) => profile.connection_id === status.connection_id)
      ? [[status.connection_id, status.container_id]] : []).sort());
  const lastTailnets = useRef<string | null>(null);
  useEffect(() => {
    if (!workspace.ready || workspace.closing || !vpn.status_loaded || vpn.status_stale) return;
    const previous = lastTailnets.current;
    lastTailnets.current = tailnets;
    if (previous !== null && previous !== tailnets) void workspace.refreshHostDiscovery();
  }, [tailnets, vpn.status_loaded, vpn.status_stale, workspace.ready, workspace.closing, workspace.refreshHostDiscovery]);
  const credential_targets = useMemo(
    () => credentialTargets(workspace.hosts, workspace.ssh_gateways),
    [workspace.hosts, workspace.ssh_gateways],
  );
  const hostConnections = useHostConnections({
    ready: workspace.ready,
    closing: workspace.closing,
    hosts: workspace.hosts.filter((host) => sidebarTargets.some((target) =>
      (target.kind === "local" ? "local" : target.host_id) === host.host_id)),
    targets: [...targets, ...sessions.map((session) => session.target), ...tabs.map((session) => session.target)],
    gateways: workspace.ssh_gateways,
    vpn_statuses: vpn.statuses,
    vpn_status_stale: vpn.status_stale,
    onPause: async (host_id) => {
      refreshGuardRef.current.recordMutation();
      workspace.update("attached_tabs", (saved) =>
        saved.some((tab) => tab.host_id === host_id) ? saved.filter((tab) => tab.host_id !== host_id) : saved);
      for (const session of sessionsRef.current) {
        if (session.target.kind === "ssh" && session.target.host_id === host_id) attachment.cancelPendingConnection(session);
      }
      await Promise.all([
        portForwarding.pauseHost(host_id),
        attachment.disconnectHost(host_id),
      ]);
    },
    onResume: (host_id) => {
      portForwarding.resumeHost(host_id);
      const target = targets.find((item) => item.kind === "ssh" && item.host_id === host_id);
      if (target?.kind === "ssh") void portForwarding.refreshHost(target);
    },
  });
  useHostConnectionNotifications(notifications, targets, hostConnections.statuses,
    new Set(attachment.states.flatMap((state) => state.session?.target.kind === "ssh" && !["idle", "ended"].includes(state.phase) ? [state.session.target.host_id!] : [])));
  const layout_sessions = useMemo(() => [...new Map(
    [...tabs, ...sessions].map((session) => [sessionKey(session), session]),
  ).values()], [sessions, tabs]);
  const session_layouts = useSessionLayouts({
    sessions: layout_sessions,
    host_connections: hostConnections.statuses,
    enabled: workspace.ready && !workspace.closing && !restartingDaemon,
    attached_session_keys: new Set(attachment.states.flatMap((state) =>
      state.phase === "attached" && state.session ? [sessionKey(state.session)] : [])),
  });
  const archived_layouts = useRef(session_layouts.layouts);
  archived_layouts.current = session_layouts.layouts;

  const daemonRestartBlocksInteractions = useCallback(
    () => daemonRestartConfirmationRef.current || restartingDaemonRef.current,
    [],
  );


  const refresh = useCallback(
    async (selectedTarget?: ConnectionTarget) => {
      if (!workspace.ready || daemonRestartBlocksInteractions()) {
        return;
      }
      const daemonEpoch = daemonEpochRef.current;
      const token = refreshGuardRef.current.begin();
      setLoading(true);
      try {
        const results = await Promise.all(
          workspace.viewRef.current.targets
            .filter(
              (target) =>
                (!selectedTarget || sameTarget(target, selectedTarget)) &&
                !hostConnections.isPaused(target) &&
                sessionsRef.current.some((session) =>
                  sameTarget(session.target, target),
                ),
            )
            .map(async (target) => {
              try {
                const ids = sessionsRef.current
                  .filter((session) => sameTarget(session.target, target))
                  .map((session) => session.session_id);
                return {
                  target,
                  response: await inspectKnownSessions(target, ids),
                } as const;
              } catch (error) {
                return { target, error } as const;
              }
            }),
        );
        if (
          daemonEpoch !== daemonEpochRef.current ||
          !refreshGuardRef.current.canApply(token)
        ) {
          return;
        }
        const refreshed = new Map<string, SessionSummary>();
        const inspections = new Map<string, ShellStateSummary>();
        const errors = new Map<string, ErrorDetails>();
        for (const result of results) {
          const key = targetKey(result.target);
          if ("error" in result) {
            errors.set(key, errorDetails(result.error));
            for (const session of sessionsRef.current.filter((session) =>
              sameTarget(session.target, result.target),
            )) {
              refreshed.set(sessionKey(session), {
                ...session,
                status: "unreachable",
              });
            }
            continue;
          }
          for (const inspection of result.response) {
            const known = sessionsRef.current.find(
              (session) =>
                sameTarget(session.target, result.target) &&
                session.session_id === inspection.session_id,
            );
            if (!known) continue;
            const identity = sessionKey(known);
            refreshed.set(
              identity,
              inspection.session ? mergeSessionObservation(known, inspection.session) : {
                ...known,
                status:
                  inspection.error?.code === "session_not_found"
                    ? "missing"
                    : "unreachable",
              },
            );
            if (inspection.shell_state) {
              inspections.set(identity, inspection.shell_state);
            } else if (inspection.error?.code !== "session_not_found") {
              errors.set(
                key,
                inspection.error ?? { code: null, message: message("shell.inspect_failed") },
              );
            }
          }
        }
        const visible = sessionsRef.current.map(
          (session) => refreshed.get(sessionKey(session)) ?? session,
        );
        const visibleIds = new Set(visible.map(sessionKey));
        sessionsRef.current = visible;
        setSessions(visible);
        setTargetErrors((current) => {
          const next = new Map(current);
          for (const { target } of results) next.delete(targetKey(target));
          for (const [key, message] of errors) next.set(key, message);
          return next;
        });
        const failed_checks = [...errors.values()].filter((error) => error.code !== "ssh_authentication_required" && error.code !== "ssh_host_disconnected" && error.code !== "session_not_found");
        setListError(failed_checks.length ? message("shell.sessions_stale") : null);
        setSessionShellStates((current) =>
          mergeShellStateInspections(current, inspections, visibleIds),
        );
        const nextTabs = reconcileTerminalTabs(
          tabsRef.current,
          visible,
          activeTabKeyRef.current,
        );
        tabsRef.current = nextTabs;
        setTabs(nextTabs);
        setTabShellStates((current) =>
          retainShellStates(current, new Set(nextTabs.map(sessionKey))),
        );
      } finally {
        if (
          daemonEpoch === daemonEpochRef.current &&
          refreshGuardRef.current.isLatest(token)
        ) {
          setLoading(false);
        }
      }
    },
    [
      daemonRestartBlocksInteractions,
      targets,
      workspace.ready,
      setSessions,
      setTabs,
      setSessionShellStates,
      hostConnections.isPaused,
    ],
  );

  const hostSuggestions = sshConfigHosts.map((host) => host.destination);
  // New connections use saved settings; live sessions retain their transport snapshots.
  const connectionTargets = useMemo(() => workspace.hosts.map((host) =>
    hostTarget(host, workspace.ssh_gateways, undefined, workspace.hosts)), [workspace.hosts, workspace.ssh_gateways]);
  // A missing preferred route must not hide the host's working alternatives.
  const connectableHostKeys = useMemo(() => new Set(connectionTargets.filter((target, index) => {
    if (target.kind !== "ssh") return false;
    if (!target.unavailable) return true;
    const host = workspace.hosts[index];
    return host.source !== "unavailable" && host.connection_methods.some(({ method_id }) => {
      if (method_id === target.method_id) return false;
      const route = hostTarget(host, workspace.ssh_gateways, method_id, workspace.hosts);
      return route.kind === "ssh" && !route.unavailable;
    });
  }).map(targetKey)), [connectionTargets, workspace.hosts, workspace.ssh_gateways]);
  const connectableTargets = connectionTargets.filter((target): target is SshConnectionTarget =>
    target.kind === "ssh" && connectableHostKeys.has(targetKey(target)));
  const settingsHost = workspace.hosts.find((host) => host.host_id === hostSettingsId);
  const settingsTarget = settingsHost && connectionTargets.find((target) => target.kind === "ssh" && target.host_id === settingsHost.host_id);
  const methodHost = workspace.hosts.find((host) => host.host_id === methodDraft?.host_id);

  function editMethod(host: WorkspaceHost, method?: WorkspaceConnectionMethod) {
    const preferred = host.connection_methods.find((item) => item.method_id === host.preferred_method_id);
    setHostSettingsId(null);
    setMethodDraft({
      host_id: host.host_id,
      host_name: host.name,
      method_id: method?.method_id ?? null,
      method_name: method?.name ?? "SSH",
      initial_target: method ? { ...method.target, ...connectionMethodOptions(method) } : undefined,
      default_target: !method && preferred ? { ...preferred.target, ...connectionMethodOptions(preferred) } : undefined,
    });
    setMethodNameOpen(!method);
  }

  async function saveNewHost(name: string, target: SshConnectionTarget, remote_info: RemoteIdentity, gateways?: WorkspaceSshGateway[]) {
    const projected_id = target.tailscale_node_id
      ? tailscaleHostId(target.tailscale_node_id)
      : target.ssh_config_alias ? projectedHostId(target.ssh_config_alias) : null;
    const projected = workspace.viewRef.current.hosts.find((host) =>
      host.host_id === projected_id && isVirtualHost(host));
    const expected = projected ? expectedHostIdentity(projected) : undefined;
    if (expected && expected.remote_id !== remote_info.remote_id)
      throw new LocalizedError("shell.discovered_identity_changed");
    const host = promoteHost(projected ? {
      ...projected,
      name,
      remote_info,
      ...(projected.expected_remote_info ? { expected_remote_info: remote_info } : {}),
      // Promotion keeps method references held by existing sessions valid.
      connection_methods: projected.connection_methods.map((method) =>
        method.method_id === projected.preferred_method_id
          ? { ...method, ...connectionMethodOptions(target), target: connectionSettings(target) }
          : method),
    } : hostFromTarget({ ...target, host_id: undefined, remote_info }, name));
    await workspace.replaceView((current) => {
      const next = gateways ? {
        ...current,
        ssh_gateways: [...current.ssh_gateways, ...gateways.filter((gateway) =>
          !current.ssh_gateways.some((saved) => saved.gateway_id === gateway.gateway_id))],
      } : current;
      return projected
        ? updateHostSettings(next, host)
        : {
          ...next,
          hosts: [...next.hosts, host],
          targets: [...next.targets, hostTarget(host, next.ssh_gateways, undefined, [...next.hosts, host])],
        };
    });
  }

  async function saveConnection(
    target: SshConnectionTarget,
    gateways: WorkspaceSshGateway[],
    remote_info: RemoteIdentity,
  ) {
    if (!methodDraft || !workspace.ready) throw new LocalizedError("shell.workspace_unavailable");
    const current = workspace.viewRef.current;
    const existing = current.hosts.find((host) => host.host_id === methodDraft.host_id);
    if (methodDraft.host_id && !existing) throw new LocalizedError("shell.host_removed_during_connect");
    const expected = existing ? expectedHostIdentity(existing) : undefined;
    if (expected && expected.remote_id !== remote_info.remote_id)
      throw new LocalizedError("shell.method_identity_changed");
    if (methodDraft.method_id && !existing?.connection_methods.some((method) => method.method_id === methodDraft.method_id))
      throw new LocalizedError("shell.method_removed_during_connect");
    const method: WorkspaceConnectionMethod = {
      method_id: methodDraft.method_id ?? crypto.randomUUID(),
      name: methodDraft.method_name,
      target: connectionSettings(target),
      ...connectionMethodOptions(target),
    };
    const host: WorkspaceHost = existing ? {
      ...promoteHost(existing),
      remote_info,
      connection_methods: methodDraft.method_id
        ? existing.connection_methods.map((item) => item.method_id === method.method_id ? method : item)
        : [...existing.connection_methods, method],
    } : {
      host_id: crypto.randomUUID(),
      name: methodDraft.host_name,
      remote_info,
      connection_methods: [method],
      preferred_method_id: method.method_id,
    };
    await workspace.replaceView((latest) => {
      const next = existing ? updateHostSettings(latest, host) : {
        ...latest,
        hosts: [...latest.hosts, host],
        targets: [...latest.targets, hostTarget(host, gateways, undefined, [...latest.hosts, host])],
      };
      return { ...next, ssh_gateways: gateways };
    });
    void workspace.refreshHostDiscovery();
    setHostSettingsId(host.host_id);
  }

  async function saveHostSettings(host: WorkspaceHost) {
    await workspace.replaceView((current) => updateHostSettings(current, promoteHost(host)));
  }

  function openHostSettings(target: ConnectionTarget) {
    if (target.kind !== "ssh" || !target.host_id) return;
    if (!paletteOpen) rememberQuickNavigationOrigin();
    setHostSettingsId(target.host_id);
  }

  const connectHostMethod = useCallback((target: ConnectionTarget, method_id?: string, resume_session_key?: string) => {
    if (target.kind !== "ssh") return;
    setHostSettingsId(null);
    setHostFlow({ target, selected_method_id: method_id, resume_session_key });
  }, [setHostFlow]);

  const showSavedShellTab = useCallback((session: SessionSummary) => {
    void attachment.detach();
    renderer?.selectSession(session);
  }, [attachment, renderer]);

  const openSessionTab = useCallback((...args: Parameters<typeof workspace.openSessionTab>) => {
    if (!workspace.openSessionTab(...args)) return false;
    tabsRef.current = workspace.viewRef.current.tabs;
    activeTabKeyRef.current = workspace.viewRef.current.active_tab_key;
    return true;
  }, [workspace.openSessionTab, workspace.viewRef]);

  const activateTab = useCallback(
    async (requestedSession: SessionSummary, options: {
      resize_with_window?: boolean;
      after_tab_key?: string;
      selection?: "activate" | "preserve";
      exact_session_id?: boolean;
    } = {}) => {
      const isCurrent = captureDaemonOperation(requestedSession.target);
      if (daemonRestartBlocksInteractions()) {
        return;
      }
      if (isClosingTab(sessionKey(requestedSession)) || hostConnections.isPaused(requestedSession.target)) {
        return;
      }
      const managed =
        requestedSession.target.kind === "local"
          ? taskWorkspaceRef.current.tasks.find(
              (task) => interactiveSessionId(task) === requestedSession.session_id,
            )
          : undefined;
      if (managed) {
        taskWorkspaceRef.current.openTask(managed);
        return;
      }
      const identity = sessionKey(requestedSession);
      // Inspection may have just completed, before React publishes new props.
      const session =
        sessionsRef.current.find((known) => sessionKey(known) === identity) ??
        requestedSession;
      if (!openSessionTab(session, options.after_tab_key, options.selection)) return;
      if (activeTabKeyRef.current !== identity) return;

      // Select the requested tab before asking for a different route. Verification
      // remaps this host's sessions to the chosen method without changing their IDs.
      if (sessionHasEnded(session) || (session.target.kind === "ssh" && session.target.unavailable)) {
        if (attachment.selectExisting(identity)) {
          setPaneFocusRequest({ session_key: identity, active_pane: true });
          return;
        }
        showSavedShellTab(session);
        if (!sessionHasEnded(session) && connectableHostKeys.has(targetKey(session.target))) {
          rememberQuickNavigationOrigin();
          connectHostMethod(session.target, undefined, identity);
        }
        return;
      }

      if (
        sameSession(attachment.state.session, session) &&
        sameSshEndpoint(attachment.state.session!.target, session.target)
      ) {
        if (
          attachment.state.phase === "attached" ||
          isRetainedPane(attachment.state) ||
          attachment.state.phase === "connecting" ||
          attachment.state.phase === "reconnecting"
        ) {
          setPaneFocusRequest({ session_key: identity, active_pane: true });
          return;
        }
        if (
          attachment.state.phase === "disconnected" ||
          attachment.state.phase === "error"
        ) {
          if (
            !isCurrent() ||
            daemonRestartBlocksInteractions()
          ) {
            return;
          }
          await attachment.reconnect();
          return;
        }
      }
      if (
        !isCurrent() ||
        daemonRestartBlocksInteractions()
      ) {
        return;
      }
      // A returning session owns its pane selection. A new connection retains
      // the attachment's usual focus-on-ready behavior.
      const returning = attachment.session_keys.has(identity);
      if (returning) setPaneFocusRequest({ session_key: identity, active_pane: true });
      await attachment.connect(session, {
        ...(returning && { focus_on_connect: false }),
        resize_with_window: options.resize_with_window ?? false,
        ...(options.exact_session_id && { exact_session_id: true }),
      });
    },
    [captureDaemonOperation, attachment, daemonRestartBlocksInteractions, isClosingTab, hostConnections.isPaused,
      openSessionTab, connectableHostKeys, connectHostMethod, showSavedShellTab],
  );

  const recoverHost = async (
    candidate: ConnectionTarget,
    remote_info: RemoteIdentity,
  ) => {
    if (candidate.kind !== "ssh") return null;
    await verifyHostConnectionStatus(candidate);
    const recovered = recoverRemoteHost(
      workspace.viewRef.current,
      candidate,
      remote_info,
    );
    if (!recovered) return null;
    await workspace.replaceView((current) => recoverRemoteHost(current, candidate, remote_info)!.view);
    if (workspace.isClosing()) throw new LocalizedError("shell.workspace_closing");
    refreshGuardRef.current.recordMutation();
    renderer?.remapSessions(recovered.key_changes);
    setTabShellStates((current) => remapStateKeys(current, recovered.key_changes));
    const host_keys = new Set(recovered.view.targets.map(targetKey));
    const recovered_key = targetKey(recovered.target);
    setTargetErrors((current) => new Map(
      [...current].filter(([key]) => host_keys.has(key) && key !== recovered_key),
    ));
    sessionsRef.current = workspace.viewRef.current.sessions;
    tabsRef.current = workspace.viewRef.current.tabs;
    activeTabKeyRef.current = workspace.viewRef.current.active_tab_key;
    portForwarding.resumeHost(candidate.host_id!);
    await portForwarding.refreshTarget(recovered.target);
    if (workspace.isClosing()) throw new LocalizedError("shell.workspace_closing");
    await verifyHostConnectionStatus(recovered.target);
    return recovered.target;
  };

  // Projected aliases have not passed through Add host's verification. Pin the
  // environment before giving them durable session or forward ownership.
  const prepareHostTarget = useCallback(async (target: ConnectionTarget): Promise<ConnectionTarget> => {
    if (target.kind !== "ssh") return target;
    if (target.unavailable) throw new Error(target.unavailable);
    const host = workspace.viewRef.current.hosts.find((item) => item.host_id === target.host_id);
    if (!host || (!isVirtualHost(host) && !host.host_id.startsWith("ssh-config:") && !host.host_id.startsWith("tailscale:"))) return target;
    const expected = expectedHostIdentity(host);
    if (expected) return { ...target, remote_info: expected };
    const pending = hostVerificationRef.current.get(host.host_id);
    if (pending) return pending;
    const verification = (async () => {
      const attempt_id = crypto.randomUUID();
      let promptRequired!: (failure: Error) => void;
      const prompted = new Promise<never>((_resolve, reject) => { promptRequired = reject; });
      const identity = await Promise.race([
        probeSshHost(target, attempt_id, () => {
          void cancelSshProbe(attempt_id).catch(() => undefined);
          promptRequired(new LocalizedError("shell.authenticate_first"));
        }),
        prompted,
      ]);
      let verified: ConnectionTarget = target;
      await workspace.replaceView((current) => {
        const recovered = recoverRemoteHost(current, target, identity);
        if (!recovered) throw new LocalizedError("shell.host_unavailable");
        verified = recovered.target;
        return recovered.view;
      });
      return verified;
    })();
    hostVerificationRef.current.set(host.host_id, verification);
    try {
      return await verification;
    } finally {
      hostVerificationRef.current.delete(host.host_id);
    }
  }, [workspace.replaceView, workspace.viewRef]);

  const portControls = usePortControls(workspace, portForwarding, prepareHostTarget,
    hostConnections.isConnected, portsVisible || !!portSelection);
  workspace.closeBlockedRef.current = () =>
    !!pendingCreation.current || renaming_ref.current || restartingDaemonRef.current ||
    taskWorkspace.busy || hasPendingTabCloses() || portControls.isBusy();

  function managePortForwards(target: ConnectionTarget, forward_id?: string, mode?: "new") {
    if (target.kind === "local" || !target.host_id) return;
    if (!paletteOpen) rememberQuickNavigationOrigin();
    setPortSelection({ host_id: target.host_id, forward_id, mode });
  }

  const resumeHost = useWorkspaceConnections({
    getView: () => workspace.viewRef.current,
    ready: workspace.ready,
    closing: workspace.closing,
    startupRoutes: workspace.startupRoutes,
    tabs,
    attached_tabs: workspace.attached_tabs,
    active_tab_key: activeTabKey,
    startupStatus: (target) => {
      if (target.kind !== "ssh") return "ready";
      if (!target.host_id || target.unavailable || !target.remote_info) return "offline";
      const status = hostConnections.statuses.get(target.host_id);
      if (!status || status.observation?.completeness === "pending") return "pending";
      return hostConnections.isConnected(target) ? "ready" : "offline";
    },
    restoreTab: (session, resize_with_window, active) => {
      const key = sessionKey(session);
      if (workspace.isClosing() || daemonRestartBlocksInteractions() || isClosingTab(key) ||
          attachment.session_keys.has(key) ||
          (session.target.kind === "local" && managed_session_ids.has(session.session_id))) return;
      const options = { resize_with_window, resize_control: true, exact_session_id: true };
      if (active) void attachment.connect(session, options);
      else void attachment.restoreBackground(session, options);
    },
    activateTab: (session) => activateTab(session, { exact_session_id: true }),
    refreshHost: refresh,
    canConnect: (target) => !hostConnections.isPaused(target),
  });

  const finishTabClose = useCallback(async (
    keys: readonly string[], daemon_epoch = daemonEpochRef.current, anchor_key?: string,
    history: readonly ClosedWorkspaceTab[] = [],
  ) => {
    // A close can finish after a drag or a different selection. Use the order
    // and selection at commit time, once the outgoing session has closed.
    const previous_key = workspace.viewRef.current.active_tab_key;
    if (!workspace.closeTabs(keys, anchor_key, history)) return;
    const current = workspace.viewRef.current;
    tabsRef.current = current.tabs;
    const remaining = new Set(current.tabs.map(sessionKey));
    setTabShellStates((cache) => retainShellStates(cache, remaining));
    const key = current.active_tab_key;
    activeTabKeyRef.current = key;
    if (previous_key === key || daemonRestartBlocksInteractions() || (key && isClosingTab(key))) return;

    setPaneFocusRequest(null);
    if (key === null) {
      await attachment.detach();
      return;
    }
    const shell = current.tabs.find((tab) => sessionKey(tab) === key);
    if (!shell) {
      // The task workspace owns the interactive terminal transition.
      focusSelectedWorkspaceTab();
      return;
    }
    if (attachment.selectExisting(key)) {
      setPaneFocusRequest({ session_key: key, active_pane: true });
    } else if ((shell.target.kind === "local_wsl" ||
        (shell.target.kind === "local" && daemon_epoch === daemonEpochRef.current)) &&
        !sessionHasEnded(shell)) {
      await attachment.connect(shell, { exact_session_id: true });
    } else {
      showSavedShellTab(shell);
      focusSelectedWorkspaceTab();
    }
  }, [workspace.closeTabs, workspace.viewRef, attachment, daemonRestartBlocksInteractions, isClosingTab, showSavedShellTab]);

  const closeArchivedTab = useCallback(async (session: SessionSummary) => {
    const epoch = daemonEpochRef.current;
    const key = sessionKey(session);
    if (daemonRestartBlocksInteractions() || !tabsRef.current.some((tab) => sessionKey(tab) === key)) return;
    await attachment.closeSession(session);
    await finishTabClose([key], epoch);
  }, [attachment, daemonRestartBlocksInteractions, finishTabClose]);

  const archiveSession = useCallback((session: SessionSummary, reason: string, mode: SessionArchiveMode = "finish", try_daemon = true) =>
    sessionCache({
      kind: "archive", host_key: targetKey(session.target), session_id: session.session_id, reason,
      layout: archived_layouts.current.get(sessionKey(session)), mode,
      target: try_daemon && !sessionNeedsConnection(session, hostConnections.isPaused(session.target))
        ? session.target : undefined,
    }), [hostConnections.isPaused]);

  const dismissingSessions = useRef(new Set<string>());
  const dismissSession = useCallback(async (session: SessionSummary) => {
    const key = sessionKey(session);
    if (isClosingTab(key) || dismissingSessions.current.has(key)) return;
    dismissingSessions.current.add(key);
    try {
      await archiveSession(session, formatText(attachment.state.message ?? message("shell.session_missing")));
      refreshGuardRef.current.recordMutation();
      setSessions((current) => removeSession(current, sessionKey(session)));
      setSessionShellStates((current) => forgetShellState(current, sessionKey(session)));
      await closeArchivedTab(session);
      await persistWorkspace();
    } catch (failure) { notifyFailure(message("shell.close_session_failed"), message("command.category_sessions"), failure); }
    finally { dismissingSessions.current.delete(key); }
  }, [archiveSession, attachment.state.message, closeArchivedTab, isClosingTab, formatText, notifyFailure, setSessions, setSessionShellStates, persistWorkspace]);

  const removeHost = useCallback(
    async (target: ConnectionTarget) => {
      if (target.kind !== "ssh" || !target.host_id || daemonRestartBlocksInteractions()) {
        return;
      }
      const host_id = target.host_id;
      const dependents = workspace.viewRef.current.hosts.filter((host) =>
        host.connection_methods.some((method) => method.target.gateway_route?.some((step) =>
          isHostRouteStep(step) && step.host_id === target.host_id)));
      if (dependents.length) {
        throw new LocalizedError("shell.host_used_as_hop", { v1: dependents.map((host) => host.name).join(", ") });
      }
      for (const forward of workspace.port_forwards.filter(
        (item) => item.host_id === target.host_id && item.enabled,
      )) {
        await portForwarding.setEnabled(target, forward, false);
      }
      const live_targets = [...attachment.states, attachment.state].flatMap(({ session }) =>
        session ? [session.target] : []);
      const routes = hostRouteSnapshots(workspace.viewRef.current, live_targets);
      const removed_routes = routes.filter((route) => route.host_id === host_id);
      const retained_routes = routes.filter((route) => route.host_id !== host_id);
      await attachment.disconnectHost(host_id, t("shell.host_removed"));
      if (removed_routes.length) await disconnectSshHost(removed_routes, retained_routes);
      for (const credentialTarget of removableHostCredentials(
        workspace.viewRef.current, host_id, attachment.state.session?.target,
      )) {
        await forgetSshCredentials(credentialTarget);
      }
      const removedTargetKey = targetKey(target);
      const nextTargets = targets.filter(
        (candidate) => !sameTarget(candidate, target),
      );
      const nextSessions = sessionsRef.current.filter(
        (session) => !sameTarget(session.target, target),
      );
      const removed_keys = workspace.viewRef.current.tabs
        .filter((tab) => sameTarget(tab.target, target)).map(sessionKey);

      refreshGuardRef.current.recordMutation();
      sessionsRef.current = nextSessions;
      setTargets(nextTargets);
      setSessions(nextSessions);
      workspace.update("port_forwards", (current) =>
        current.filter((forward) => forward.host_id !== target.host_id),
      );
      await finishTabClose(removed_keys);
      await persistWorkspace();
      setSessionShellStates((current) =>
        retainShellStates(current, new Set(nextSessions.map(sessionKey))),
      );
      setTargetErrors((current) => {
        const next = new Map(current);
        next.delete(removedTargetKey);
        return next;
      });
    },
    [
      attachment,
      daemonRestartBlocksInteractions,
      targets,
      setTargets,
      setSessions,
      finishTabClose,
      setSessionShellStates,
      persistWorkspace,
      portForwarding.setEnabled,
      workspace.port_forwards,
      workspace.update,
    ],
  );

  const rememberSession = useCallback((session: SessionSummary, cwd?: string | null, display?: string) => {
    refreshGuardRef.current.recordMutation();
    const save = workspace.rememberSession(session, cwd, display);
    sessionsRef.current = workspace.viewRef.current.sessions;
    return save;
  }, [workspace.rememberSession, workspace.viewRef]);

  const create = useCallback(
    async (
      target: ConnectionTarget,
      { cwd, display, after_tab_key, shell }: { cwd: string | null; display?: string; after_tab_key?: string; shell?: WindowsShell },
    ): Promise<void> => {
      if (
        !workspace.ready ||
        workspace.isClosing() ||
        pendingCreation.current ||
        daemonRestartConfirmationRef.current ||
        restartingDaemonRef.current
      ) {
        throw new LocalizedError("shell.creation_unavailable");
      }
      const isCurrent = captureDaemonOperation(target);
      const initial_key = workspace.viewRef.current.active_tab_key;
      const request = { target, navigated: false };
      pendingCreation.current = request;
      setCreating(true);
      try {
        const session = await createSession({
          target,
          working_directory: cwd,
          ...(shell ? { shell } : {}),
          terminal_size: measuredSize(renderer),
        });
        if (!isCurrent()) {
          return;
        }
        try {
          const save = rememberSession(session, cwd, display);
          if (!save) return;
          if (after_tab_key) insertAfter(sessionsRef.current, session, after_tab_key);
          await save;
        } catch {
          // Workspace persistence owns its notification-center error and retry.
          // Creation succeeded, so retrying the input flow would duplicate it.
          return;
        }
        if (!isCurrent()) return;
        try {
          // A tab close can commit a new selection before React renders it.
          const moved = request.navigated || workspace.viewRef.current.active_tab_key !== initial_key;
          await activateTab(session, {
            resize_with_window: true,
            after_tab_key,
            selection: moved ? "preserve" : "activate",
          });
        } catch (failure) {
          // Creation already succeeded: close the input flow rather than offer
          // a retry that would create a second persistent shell.
          if (isCurrent()) {
            notifyFailure(message("shell.tab_open_failed"), message("command.category_sessions"), failure,
              message("shell.tab_open_failed_detail", { session: session.name, detail: localizedErrorText(failure) }),
            );
          }
        }
      } finally {
        if (isCurrent()) {
          pendingCreation.current = null;
          setCreating(false);
        }
      }
    },
    [captureDaemonOperation, activateTab, renderer, workspace.ready, workspace.isClosing, workspace.viewRef, rememberSession, insertAfter],
  );

  const paneUndo = usePaneUndo({
    views: session_layouts.views,
    disabled: !workspace.ready || workspace.closing || restartingDaemon,
    failed: (error) => notifyFailure(message("pane.undo_failed"), message("pane.category"), error),
    restored: async (owner, view, terminal_id) => {
      const terminal = view.terminals[0];
      if (!terminal) return;
      const session = { ...owner, ...terminal, name: view.session_name, session_id: view.session_id, view_id: view.view_id };
      await rememberSession(session);
      session_layouts.observeView(session, view);
      await activateTab(session, { exact_session_id: true });
      setPaneFocusRequest({ session_key: sessionKey(session), terminal_id });
    },
  });

  async function removeEmptySession(session: SessionSummary) {
    refreshGuardRef.current.recordMutation();
    await closeArchivedTab(session);
    setSessions((current) => removeSession(current, sessionKey(session)));
    setSessionShellStates((current) => forgetShellState(current, sessionKey(session)));
    await persistWorkspace();
  }

  const rememberPromotedSession = useCallback(
    async (session: SessionSummary) => {
      if (!workspace.ready || daemonRestartBlocksInteractions()) return;
      // The callback captured at move time still has the pane's folder,
      // even if the new owner was already announced on the attachment.
      const shell = focused_pane && focused_pane.session_key === attachment.selected_session_key &&
        focused_pane.terminal_id === session.terminal_id ? focused_pane.shell_state : null;
      await rememberSession(session, shell?.cwd, shell?.cwd_display ?? undefined);
    },
    [workspace.ready, daemonRestartBlocksInteractions, rememberSession, focused_pane, attachment.selected_session_key],
  );

  const forgetSession = useCallback(
    async (session: SessionSummary) => {
      if (daemonRestartBlocksInteractions() || isClosingTab(sessionKey(session))) return;
      attachment.cancelPendingConnection(session);
      refreshGuardRef.current.recordMutation();
      await archiveSession(session, t("shell.removed_from_client"));
      await closeArchivedTab(session);
      setSessions((current) => removeSession(current, sessionKey(session)));
      setSessionShellStates((current) =>
        forgetShellState(current, sessionKey(session)),
      );
      await persistWorkspace();
    },
    [
      attachment,
      archiveSession,
      closeArchivedTab,
      isClosingTab,
      daemonRestartBlocksInteractions,
      setSessions,
      setSessionShellStates,
      persistWorkspace,
    ],
  );

  const canTerminate = useCallback((session: SessionSummary) =>
    !terminationBlockReason(session, hostConnections.isPaused(session.target)), [hostConnections.isPaused]);

  const close = useCallback(
    async (session: SessionSummary) => {
      const isCurrent = captureDaemonOperation(session.target);
      const identity = sessionKey(session);
      if (
        daemonRestartBlocksInteractions() ||
        isClosingTab(identity) || closingSessionKeysRef.current.has(identity)
      ) {
        return;
      }
      closingSessionKeysRef.current.add(identity);
      setClosingSessionKeys((current) => {
        const next = new Set(current);
        next.add(identity);
        return next;
      });
      try {
        attachment.cancelPendingConnection(session);
        const reason = t("shell.session_terminated");
        const snapshot = await archiveSession(session, reason, "before_terminate");
        if (!isCurrent() || !canTerminate(session)) return;
        try {
          await killSession({
            target: session.target,
            session_id: session.session_id,
          });
        } catch (error) {
          if (!isCurrent()) {
            return;
          }
          if (errorCode(error) !== "session_not_found") {
            notifyFailure(message("shell.terminate_failed"), message("command.category_sessions"), error);
            return;
          }
        }
        if (!isCurrent()) {
          return;
        }
        const use_saved = snapshot.kind === "archived" && snapshot.daemon_snapshot;
        await archiveSession(session, reason, use_saved ? "use_saved" : "finish", false);
        refreshGuardRef.current.recordMutation();
        setSessions((current) => {
          const next = removeSession(current, identity);
          sessionsRef.current = next;
          return next;
        });
        setTabShellStates((current) => forgetShellState(current, identity));
        setSessionShellStates((current) => forgetShellState(current, identity));
        await closeArchivedTab(session);
        // The session is hidden after either an accepted kill or a not-found
        // response, which means another actor already achieved the same result.
      } catch (failure) {
        notifyFailure(message("shell.terminate_failed"), message("command.category_sessions"), failure);
      } finally {
        closingSessionKeysRef.current.delete(identity);
        if (isCurrent()) {
          setClosingSessionKeys((current) => {
            const next = new Set(current);
            next.delete(identity);
            return next;
          });
        }
      }
    },
    [captureDaemonOperation, attachment, archiveSession, closeArchivedTab, isClosingTab, daemonRestartBlocksInteractions, canTerminate],
  );

  function requestSessionAction(action: SessionAction, session: SessionSummary) {
    const key = sessionKey(session);
    if (action === "terminate" && !canTerminate(session)) return;
    if (daemonRestartBlocksInteractions() || confirmation_ref.current ||
      closingSessionKeysRef.current.has(key) || isClosingTab(key)) return;
    if (!paletteOpen) rememberQuickNavigationOrigin();
    setPaletteOpen(false);
    const pending = { action, session_key: key };
    confirmation_ref.current = pending;
    setConfirmation(pending);
  }

  function cancelSessionAction() {
    confirmation_ref.current = null;
    setConfirmation(null);
    restoreQuickNavigationOrigin();
  }

  function confirmSessionAction(action: SessionAction, session: SessionSummary) {
    // The native menu and dialog can both submit before React rerenders.
    // Consume only this prompt, once, and never substitute the active tab.
    if (daemonRestartBlocksInteractions() || !confirmation || confirmation_ref.current !== confirmation ||
      confirmation.action !== action || confirmation.session_key !== sessionKey(session)) return;
    const current = sessionsRef.current.find((item) => sessionKey(item) === confirmation.session_key);
    if (!current || (action === "terminate" && !canTerminate(current))) return;
    quick_navigation_origin.current = null;
    confirmation_ref.current = null;
    setConfirmation(null);
    if (action === "terminate") return close(current);
    return forgetSession(current).catch((failure) =>
      notifyFailure(message("shell.remove_session_failed"), message("command.category_sessions"), failure),
    );
  }

  const setDaemonRestartConfirmation = useCallback((pending: boolean) => {
    daemonRestartConfirmationRef.current = pending;
    setDaemonRestartConfirmationPending(pending);
  }, []);

  const clearLocalDaemonState = useCallback(() => {
    daemonEpochRef.current += 1;
    refreshGuardRef.current.recordMutation();
    const isLocalKey = (key: string | null) => key !== null && targetKeyFromSessionKey(key) === "local";
    closingSessionKeysRef.current = new Set([...closingSessionKeysRef.current].filter((key) => !isLocalKey(key)));
    if (pendingCreation.current?.target.kind === "local") {
      pendingCreation.current = null;
      setCreating(false);
      setNewShell(null);
    }
    renderer?.forgetLocalSessions();
    attachment.resetAfterDaemonRestart();
    const markLocalMissing = (current: SessionSummary[]): SessionSummary[] =>
      current.map((session) =>
        session.target.kind === "local"
          ? { ...session, status: "missing" }
          : session,
      );
    setSessions(markLocalMissing);
    setTabs(markLocalMissing);
    if (isLocalKey(confirmation_ref.current?.session_key ?? null)) {
      quick_navigation_origin.current = null;
      confirmation_ref.current = null;
      setConfirmation(null);
    }
    setClosingSessionKeys(new Set(closingSessionKeysRef.current));
    cancelTabCloses(isLocalKey);
    setLoading(false);
    setListError(null);
    setTargetErrors((current) => {
      const next = new Map(current);
      next.delete("local");
      return next;
    });
  }, [attachment, cancelTabCloses, renderer, setSessions, setTabs]);

  const component_event_error = useComponentActionEvents((event, affected) => {
    const affected_keys = new Set(affected.map(sessionKey));
    for (const session of [...sessionsRef.current, ...tabsRef.current]) {
      if (componentResetMatches(event, session, null)) affected_keys.add(sessionKey(session));
    }
    XtermRenderer.forgetRestartedSessions(affected_keys);
    if (event.scope === "local") {
      clearLocalDaemonState();
      return;
    }
    refreshGuardRef.current.recordMutation();
    if (confirmation_ref.current && affected_keys.has(confirmation_ref.current.session_key)) {
      cancelSessionAction();
    }
    cancelTabCloses((key) => affected_keys.has(key));
    attachment.forgetRestartedSessions(affected_keys);
    const markMissing = (current: SessionSummary[]) => current.map((session) => affected_keys.has(sessionKey(session)) ? { ...session, status: "missing" as const } : session);
    setSessions(markMissing);
    setTabs(markMissing);
    setTabShellStates((current) => new Map([...current].filter(([key]) => !affected_keys.has(key))));
    setSessionShellStates((current) => new Map([...current].filter(([key]) => !affected_keys.has(key))));
  });
  useEffect(() => {
    if (component_event_error) notifications.report("component_events", {
      severity: "error", title: message("shell.maintenance"), source: message("shell.maintenance"), message: component_event_error,
    });
    else notifications.resolve("component_events");
  }, [component_event_error, notifications]);

  const executeAboutAction = async (preflight: ComponentActionPreflight) => {
    const execute = () => executeComponentAction(preflight.action_token);
    if (preflight.component === "ctl-taskd" && preflight.location === "local") return taskWorkspace.performComponentAction(execute);
    if (preflight.component !== "ctmuxd" || preflight.location !== "local") return execute();
    if (restartingDaemonRef.current || pendingCreation.current) throw new LocalizedError("shell.wait_local_operation");
    restartingDaemonRef.current = true;
    setRestartingDaemon(true);
    const before = daemonEpochRef.current;
    try {
      const result = await execute();
      // Native events also update other windows. A successful result is a
      // fallback if this window did not receive the committed reset event.
      if (daemonEpochRef.current === before) clearLocalDaemonState();
      return result;
    } finally {
      restartingDaemonRef.current = false;
      setRestartingDaemon(false);
    }
  };

  const restartDaemon = useCallback(async () => {
    if (restartingDaemonRef.current) {
      return;
    }
    restartingDaemonRef.current = true;
    setDaemonRestartConfirmation(false);
    setRestartingDaemon(true);
    try {
      await restartLocalDaemon();
      clearLocalDaemonState();
      notifications.notify("local_daemon_restart", { severity: "success", title: message("shell.daemon_restarted"), source: message("shell.maintenance"), message: message("shell.daemon_restart_complete") });
    } catch (error) {
      if (!restartFailurePreservesLocalState(errorCode(error))) {
        clearLocalDaemonState();
      }
      notifyFailure(message("shell.restart_failed"), message("shell.maintenance"), error);
    } finally {
      restartingDaemonRef.current = false;
      setRestartingDaemon(false);
      setLoading(false);
    }
  }, [clearLocalDaemonState, setDaemonRestartConfirmation]);

  const requestDaemonRestart = useCallback(() => {
    if (restartingDaemonRef.current) {
      return;
    }
    setPaletteOpen(false);
    setDaemonRestartConfirmation(true);
  }, [setDaemonRestartConfirmation]);

  const cancelDaemonRestart = useCallback(() => {
    if (!daemonRestartConfirmationRef.current) {
      return;
    }
    setDaemonRestartConfirmation(false);
    deferTerminalFocus();
  }, [deferTerminalFocus, setDaemonRestartConfirmation]);

  const confirmDaemonRestart = useCallback(() => {
    if (!daemonRestartConfirmationRef.current || restartingDaemonRef.current) {
      return;
    }
    void restartDaemon();
  }, [restartDaemon]);

  useSessionAttachmentObservations({
    active: attachment.session_state,
    attachments: attachment.states,
    sessions: { ref: sessionsRef, set_sessions: setSessions, set_shell_states: setSessionShellStates },
    tabs: { ref: tabsRef, set_sessions: setTabs, set_shell_states: setTabShellStates },
    refresh_guard: refreshGuardRef.current,
  });

  const attachment_states = useMemo(() => new Map(attachment.states.flatMap((state) =>
    state.session ? [[sessionKey(state.session), state] as const] : [],
  )), [attachment.states]);
  useEffect(() => {
    if (!workspace.ready || workspace.isClosing()) return;
    workspace.update("attached_tabs", () =>
      rememberAttachedTabs(workspace.viewRef.current, attachment_states, hostConnections.isPaused));
  }, [workspace.ready, workspace.isClosing, workspace.update, workspace.viewRef, tabs,
    attachment_states, hostConnections.isPaused]);

  const activeTab = tabs.find((tab) => sessionKey(tab) === activeTabKey) ?? null;
  const { session: observed_session, shell_state: observed_shell } = attachment.state;
  const {
    attached_key: attachedSessionKey,
    directory, status_shell, has_focused_pane, focused_exit, secondary,
    active_shell_state: activeShellState,
    displayed_sessions: displayedSessionShellStates,
    displayed_tabs: displayedTabShellStates,
  } = useMemo(() => tabShellPresentation({
    sessions, active_tab: activeTab, selected_key: attachment.selected_session_key, focused_pane,
    session: observed_session, shell_state: observed_shell,
    session_cache: sessionShellStates, tab_cache: tabShellStates,
  }), [sessions, activeTab, attachment.selected_session_key, focused_pane, observed_session, observed_shell, sessionShellStates, tabShellStates]);
  const activeTitle = formatTerminalTitle(activeTab, activeShellState);
  const show_start = workspace.ready && !taskWorkspace.active && attachment.state.phase === "idle" &&
    attachment.state.session === null && !attachment.selected_session_key && !attachment.state.error_code;
  const saved_tab = show_start ? activeTab : null;
  const saved_target = saved_tab?.target;
  const saved_host = saved_target?.kind === "ssh"
    ? workspace.hosts.find((host) => host.host_id === saved_target.host_id)
    : undefined;
  const saved_connection = saved_host && hostConnections.statuses.get(saved_host.host_id);
  const show_terminal = !utility_page && !saved_tab && (!taskWorkspace.active ||
    (taskWorkspace.activeTask?.definition.execution_mode === "interactive" && !!taskWorkspace.activeTask.active_run));
  const shell_visible = show_terminal && !!activeTab && attachedSessionKey === activeTabKey;
  // A retained primary can share a live grid with an attached sibling.
  // Local text fitting and size readouts follow that grid, independent of resize control.
  const visible_grid_key = show_terminal && attachment.session_state.phase === "attached" &&
    attachedSessionKey === attachment.selected_session_key ? attachedSessionKey : null;
  const live_grid_size = visible_grid_key ? session_layouts.canvasSize(observed_session) : null;
  const viewport_mode = viewportMode(visible_grid_key ? viewport.modes.get(visible_grid_key) : undefined,
    resize_control_status === "owned", resize_with_window);
  const selectViewportMode = (mode: ViewportMode) => {
    if (!visible_grid_key || daemonRestartBlocksInteractions()) return;
    viewport.select(visible_grid_key, mode);
    if ((mode === "resize") !== resize_with_window) return attachment.toggleResizeWithWindow();
  };
  const grid_fit = useGridFit(renderer, visible_grid_key, live_grid_size, open_session_keys, viewport_mode, selectViewportMode);
  const shell_tab = !utility_page && !taskWorkspace.active && activeTab &&
    !(activeTab.target.kind === "local" && managed_session_ids.has(activeTab.session_id))
    ? activeTab : null;
  const pane_phase = secondary?.phase ?? attachment.state.phase;
  const pane_ended = shell_visible && (focused_exit || pane_phase === "ended");
  const new_tab_source = shell_visible && shell_tab && !sessionHasEnded(shell_tab) && pane_phase === "attached"
    ? directory : null;
  const folder_sources = {
    sessions, shell_states: displayedSessionShellStates, active_key: activeTabKey,
    current_folder: activeTab && new_tab_source ? { target: activeTab.target, cwd: new_tab_source.cwd } : null,
    recent_keys: recent_tab_keys, managed_ids: managed_session_ids,
  };

  const folder_copy = useStatusCopy();

  function canLaunchInFolder(target: ConnectionTarget) {
    return target.kind !== "ssh" || (!!target.remote_info?.remote_id && connectableHostKeys.has(targetKey(target)) &&
      connectionTargets.some((host) => directoryDraftKey(host) === directoryDraftKey(target)));
  }

  function folderForSession(session: SessionSummary) {
    const key = sessionKey(session);
    const focused = shell_visible && key === activeTabKey;
    // A retained split can supply its own last path, never its sibling's.
    if (focused && (!has_focused_pane || (!pane_ended && new_tab_source?.session_key !== key))) return null;
    const shell = focused ? status_shell
      : saved_tab && key === activeTabKey ? activeShellState
      : displayedSessionShellStates.get(key);
    const folder = sessionFolder(session, shell, managed_session_ids);
    if (!folder) return null;
    const ended = (focused && pane_ended) || sessionHasEnded(session);
    return {
      ...folder, ended, can_review: canLaunchInFolder(session.target),
      focused: focused && !ended && pane_phase === "attached",
    };
  }

  function actionFolder(session: SessionSummary) {
    const folder = folderForSession(session);
    if (!folder || /[\r\n\0]/.test(folder.display)) return undefined;
    return { display: folder.display, focused: folder.focused };
  }

  function tabLaunchSource(): TabLaunchSource | null {
    if (!open_tab_keys.size) return { kind: "empty" };
    if (new_tab_source) return { kind: "current", display: new_tab_source.display };
    if (!shell_tab || !canLaunchInFolder(shell_tab.target)) return null;
    const host = shell_tab.target.kind === "local" ? t("new_shell.local") : targetLabel(shell_tab.target, locale);
    const tab_key = sessionKey(shell_tab);
    if (saved_tab || pane_ended || sessionHasEnded(shell_tab)) {
      const folder = folderForSession(shell_tab);
      if (folder) return {
        kind: "folder", origin: folder.ended ? "ended" : "saved", display: folder.display, session_key: tab_key, host,
      };
      // Only an ordinary saved tab can start at the host without a known path.
      return saved_tab && !sessionHasEnded(saved_tab) ? { kind: "host", origin: "saved", tab_key, host } : null;
    }
    // Wait for the selected pane before offering a host when its shell
    // integration doesn't supply a folder.
    if (shell_visible && observed_session && has_focused_pane &&
        pane_phase === "attached" &&
        directoryDraftKey(shell_tab.target) === directoryDraftKey(observed_session.target)) {
      return { kind: "host", origin: "live", tab_key, host };
    }
    return null;
  }

  const launch_source = tabLaunchSource();

  function folderActions(session: SessionSummary): MenuAction[] {
    const folder = folderForSession(session);
    if (!folder) return [];
    const session_key = sessionKey(session);
    const actions: MenuAction[] = [];
    const busy = closingSessionKeys.has(session_key) || closingTabKeys.has(session_key);
    if (folder.can_review) actions.push({
      title: t(folder.ended ? "new_shell.in_last_folder" : "new_shell.in_folder"),
      icon: "folder", directory: folder.display, tooltip: folder.cwd,
      disabled: creating || busy,
      run: () => executeCommandById(COMMAND_IDS.newShell, { session_key }),
    });
    // Copying a known path never requires an available connection method.
    actions.push({
      title: t(folder.ended ? "status.copy_last_folder" : "status.copy_folder"), icon: "copy", tooltip: folder.cwd,
      directory: folder.can_review ? undefined : folder.display, disabled: busy,
      description: folder.cwd,
      run: () => void folder_copy.copy({ name: session_key, raw: folder.cwd }),
    });
    return actions;
  }

  const focus_mode = focus_requested && shell_visible;
  const show_sidebar = sidebar_visible && !focus_mode;
  // Browsing another attached shell keeps the layout. A task, saved tab or
  // utility page needs normal navigation, including when the user returns.
  useEffect(() => {
    if (!shell_visible) setFocusRequested(false);
  }, [shell_visible]);
  useWindowTitle(
    utility_page ? (utility_page === "about" ? t("command.category_about") : t("command.category_credentials")) : taskWorkspace.active
      ? (taskWorkspace.activeTask?.definition.name ??
          taskWorkspace.activeSaved?.definition.name ??
          t("shell.saved_task"))
      : compactTerminalTitleParts(activeTitle),
  );

  const commands: AppCommand[] = buildTerminalCommands(
    {
      targets,
      connectableHostKeys,
      isHostPaused: hostConnections.isPaused,
      sessions,
      tab_order: workspace.tab_order,
      unseen_output_keys,
      activeSessionKey: activeTabKey,
      attachmentSessionKey: attachedSessionKey,
      phase: attachment.state.phase,
      sessionPhase: attachment.session_state.phase,
      inputOwned: attachment.state.input_lease.owned_by_client,
      resizeWithWindow: viewport_mode === "resize",
      resizeControlStatus: resize_control_status,
      listLoading: loading,
      creating,
      newShellOpen,
      sessionDirectory: (session) => {
        const folder = folderForSession(session);
        return folder?.can_review ? folder.cwd : undefined;
      },
      pendingCloseSessionKey: confirmation?.action === "terminate" ? confirmation.session_key : null,
      closingSessionKeys,
      closingTabKeys,
      terminalReady: renderer !== null,
      tabLaunchSource: launch_source,
      focusedPane: has_focused_pane ? focused_pane : null,
      daemonRestartConfirmationPending,
      restartingDaemon,
      shortcutPlatform,
    },
    {
      showPalette: () => {
        rememberQuickNavigationOrigin();
        setPaletteOpen(true);
      },
      showAddHost: openAddHost,
      showAddRoutedHost: openAddHost,
      showAddExistingSession: (target) => {
        if (!paletteOpen) rememberQuickNavigationOrigin();
        setSessionImport({ target });
      },
      forgetSession: (session) => requestSessionAction("remove", session),
      showNewShell: (request) => {
        if (!daemonRestartBlocksInteractions()) {
          if (!paletteOpen) rememberQuickNavigationOrigin();
          setNewShell(request);
        }
      },
      openShellTab: () => {
        if (new_tab_source && activeTab && activeTabKeyRef.current === new_tab_source.session_key) {
          void create(activeTab.target, {
            cwd: new_tab_source.cwd, display: new_tab_source.display, after_tab_key: new_tab_source.session_key,
            shell: isLocalWslFolder(activeTab.target, new_tab_source.cwd) ? "wsl" : undefined,
          }).catch(
            (failure) => notifyFailure(message("shell.create_failed"), message("command.category_sessions"), failure),
          );
        }
      },
      refreshSessions: () => void workspace.refreshHostDiscovery().then(() =>
        Promise.all([refresh(), hostConnections.refresh()])),
      selectSession: selectShellTab,
      browseAdjacentTab: (direction, eligible) => {
        const current = workspace.viewRef.current;
        const order = workspaceTabOrder(current);
        // Keep the active tab as the starting point even when it is closing.
        const available = new Set(order.filter((key) => canSelectTab(key) && (!eligible || eligible.has(key))));
        const key = adjacentTabKey(order, current.active_tab_key, direction, available);
        if (key) browseWorkspaceTab(key, "content");
      },
      browseTabAt: (index) => {
        const key = workspaceTabOrder(workspace.viewRef.current)[index];
        if (key) browseWorkspaceTab(key, "content");
      },
      closeTab: (key) => closeOpenTabs([key]),
      requestCloseSession: (session) => requestSessionAction("terminate", session),
      confirmCloseSession: (session) => confirmSessionAction("terminate", session),
      toggleInput: () => {
        if (!daemonRestartBlocksInteractions()) {
          void attachment.toggleInputLease();
        }
      },
      toggleResizeWithWindow: () => {
        if (!daemonRestartBlocksInteractions()) {
          if (paletteOpen) resumeActivePane();
          return selectViewportMode(viewport_mode === "resize" ? "fixed" : "resize");
        }
      },
      requestResizeControl: (acquire) => {
        if (daemonRestartBlocksInteractions()) return;
        if (paletteOpen) resumeActivePane();
        return attachment.requestResizeControl(acquire);
      },
      reconnect: () => {
        if (!daemonRestartBlocksInteractions()) {
          void attachment.reconnect();
        }
      },
      focusTerminal: resumeActivePane,
      requestDaemonRestart,
      connectHost: (target) => {
        if (!paletteOpen) rememberQuickNavigationOrigin();
        setPaletteOpen(false);
        const resume_key = saved_tab && sameTarget(saved_tab.target, target) ? sessionKey(saved_tab) : undefined;
        connectHostMethod(target, undefined, resume_key);
      },
      showConnectHost: () => {
        if (!paletteOpen) rememberQuickNavigationOrigin();
        setPaletteOpen(false);
        setConnectPicker({});
      },
      configureHost: openHostSettings,
      removeHost: openHostSettings,
      managePortForwards: (target) => { void managePortForwards(target); },
      saveWorkspace: () => persistWorkspace(true).catch(() => {}),
      configureKeybindings: () => setKeybindingsOpen(true),
      reloadKeybindings: keybindings.reload,
    },
    locale,
  ).map((command) => ({
    ...command,
    keybinding: keybindings.bindings.get(command.id),
  }));
  for (const pane_command of pane_commands) {
    const command = { ...pane_command, keybinding: keybindings.bindings.get(pane_command.id) };
    const index = commands.findIndex((candidate) => candidate.id === command.id);
    if (index >= 0) commands[index] = command;
    else commands.push(command);
  }
  const addCommands = (...definitions: LocalizedCommand[]) => {
    commands.push(...definitions.map((definition) => localizeCommand(locale, definition)));
  };
  for (const [id, title, direction] of [
    [COMMAND_IDS.moveTabLeft, "command.move_tab_left", -1],
    [COMMAND_IDS.moveTabRight, "command.move_tab_right", 1],
  ] as const) {
    addCommands({
      id,
      title: message(title),
      category: message("command.category_view"),
      keywords: ["reorder", "arrange"],
      enabled: !!workspaceTabMove(activeTabKey, direction),
      keybinding: keybindings.bindings.get(id),
      focusTerminalAfterRun: false,
      isEnabled: (args) => !!workspaceTabMove(args.session_key ?? activeTabKeyRef.current, direction),
      run: (args) => {
        const key = args?.session_key ?? activeTabKeyRef.current;
        const placement = workspaceTabMove(key, direction);
        if (key && placement) moveWorkspaceTab(key, placement);
        if (paletteOpen) restoreQuickNavigationOrigin();
      },
    });
  }
  for (const [id, title, pinned] of [
    [COMMAND_IDS.pinTab, "command.pin_tab", true],
    [COMMAND_IDS.unpinTab, "command.unpin_tab", false],
  ] as const) {
    addCommands({
      id,
      title: message(title),
      category: message("command.category_view"),
      keywords: ["tab", "pin"],
      enabled: tabPinState(activeTabKey) === !pinned,
      keybinding: keybindings.bindings.get(id),
      focusTerminalAfterRun: false,
      isEnabled: (args) => tabPinState(args.session_key ?? activeTabKeyRef.current) === !pinned,
      run: (args) => {
        const key = args?.session_key ?? activeTabKeyRef.current;
        if (key && tabPinState(key) === !pinned) workspace.setTabPinned(key, pinned);
        if (paletteOpen) restoreQuickNavigationOrigin();
      },
    });
  }
  addCommands({
    id: COMMAND_IDS.renameSession,
    category: message("command.category_sessions"),
    title: message("command.rename_session"),
    keywords: ["session", "tab", "name"],
    enabled: canRenameSession(),
    keybinding: keybindings.bindings.get(COMMAND_IDS.renameSession),
    focusTerminalAfterRun: false,
    isEnabled: (args) => canRenameSession(args.session_key),
    run: (args) => {
      const session = renameCandidate(args?.session_key);
      if (session) {
        if (!paletteOpen) rememberQuickNavigationOrigin();
        setPendingRename(session);
      }
    },
  });
  for (const [id, title, action] of [
    [COMMAND_IDS.increaseTextSize, "command.increase_text_size", "increase"],
    [COMMAND_IDS.decreaseTextSize, "command.decrease_text_size", "decrease"],
    [COMMAND_IDS.resetTextSize, "command.reset_text_size", "reset"],
  ] as const) {
    addCommands({
      id,
      title: message(title),
      category: message("command.category_view"),
      keywords: ["font", "zoom", "text"],
      enabled: show_terminal && !!observed_session,
      keybinding: keybindings.bindings.get(id),
      focusTerminalAfterRun: false,
      run: () => {
        (grid_fit?.adjust ?? adjustTextSize)(action);
        resumeActivePane();
      },
    });
  }
  // A utility page can hide even a single tab with fresh output.
  const can_switch_tab = workspace.ready && !workspace.closing &&
    !daemonRestartBlocksInteractions() && workspace.tab_order.some((key) =>
      (utility_page || key !== activeTabKey) && !pending_tab_keys.has(key));
  const focus_title = focus_mode ? "command.exit_focus_mode" : "command.enter_focus_mode";
  addCommands({
    id: COMMAND_IDS.toggleSidebar,
    title: message(show_sidebar ? "shell.hide_sidebar" : "shell.show_sidebar"),
    category: message("command.category_view"),
    keywords: ["toggle", "sidebar", "sessions", "tools", "navigation"],
    enabled: true,
    keybinding: keybindings.bindings.get(COMMAND_IDS.toggleSidebar),
    focusTerminalAfterRun: false,
    run: toggleSidebar,
  });
  addCommands({
    id: COMMAND_IDS.toggleFocusMode,
    title: message(focus_title),
    category: message("command.category_view"),
    keywords: ["focus", "distraction", "zen", "tabs", "sidebar"],
    enabled: shell_visible,
    disabledReason: shell_visible ? undefined : t("command.focus_mode_unavailable"),
    keybinding: keybindings.bindings.get(COMMAND_IDS.toggleFocusMode),
    focusTerminalAfterRun: false,
    run: () => {
      setFocusRequested(!focus_mode);
      resumeActivePane();
    },
  });
  addCommands({
    id: COMMAND_IDS.sessionDetails,
    title: message("status.session_details"),
    category: message("command.category_view"),
    keywords: ["status", "shell", "folder", "path", "directory", "copy", "command", "pane", "input"],
    enabled: show_terminal && !!attachedSessionKey && attachedSessionKey === attachment.selected_session_key &&
      (shell_visible || !!taskWorkspace.active),
    disabledReason: t("status.no_active_session"),
    keybinding: keybindings.bindings.get(COMMAND_IDS.sessionDetails),
    focusTerminalAfterRun: false,
    run: () => session_details.current?.open(resumeActivePane),
  });
  const has_active_row = taskWorkspace.active
    ? !!taskWorkspace.activeTask && !!interactiveSessionId(taskWorkspace.activeTask)
    : !!activeTab && !(activeTab.target.kind === "local" && managed_session_ids.has(activeTab.session_id)) &&
      sessions.some((session) => sessionKey(session) === activeTabKey);
  addCommands({
    id: COMMAND_IDS.showActiveSession,
    title: message("sidebar.reveal"),
    category: message("command.category_view"),
    keywords: ["sidebar", "host", "locate", "task"],
    enabled: !utility_page && canChangeWorkspaceTabs() && has_active_row && !!activeTabKey &&
      !closingSessionKeys.has(activeTabKey) && !closingTabKeys.has(activeTabKey),
    disabledReason: t("command.no_active_session"),
    keybinding: keybindings.bindings.get(COMMAND_IDS.showActiveSession),
    focusTerminalAfterRun: false,
    run: () => {
      const reveal = session_list.current?.showActiveSession;
      if (!reveal) return;
      setPaneFocusRequest(null);
      setFocusRequested(false);
      setSidebarVisible(true);
      if (workspace.sidebar_view !== "sessions") workspace.update("sidebar_view", "sessions");
      reveal();
    },
  });
  addCommands({
    id: COMMAND_IDS.switchTab,
    category: message("command.category_view"),
    title: message("tabs.switcher_title"),
    keywords: ["tabs", "recent", "search"],
    enabled: can_switch_tab,
    keybinding: keybindings.bindings.get(COMMAND_IDS.switchTab),
    focusTerminalAfterRun: false,
    run: () => {
      if (!paletteOpen) rememberQuickNavigationOrigin();
      setRecentTabsOpen(true);
    },
  });
  // The switcher fills its list with unvisited tabs. Going back should only
  // target a tab this window has actually shown, regardless of strip order.
  const last_used_tab = recent_tab_keys.find((key) =>
    key !== activeTabKey && open_tab_keys.has(key) && !pending_tab_keys.has(key));
  addCommands({
    id: COMMAND_IDS.lastUsedTab,
    category: message("command.category_view"),
    title: message("command.last_used_tab"),
    keywords: ["back", "recent", "toggle", "tab"],
    enabled: can_switch_tab && !!last_used_tab,
    disabledReason: last_used_tab ? undefined : t("command.no_last_used_tab"),
    keybinding: keybindings.bindings.get(COMMAND_IDS.lastUsedTab),
    focusTerminalAfterRun: false,
    run: () => {
      if (last_used_tab) browseWorkspaceTab(last_used_tab, "content");
    },
  });
  const reopenable = useMemo(() => reopenableTabs(workspace, workspace.closed_tabs),
    [workspace.tabs, workspace.task_tabs, workspace.sessions, workspace.task_references, workspace.closed_tabs]);
  const reopen_label = reopenable[0] && describeClosedTab(reopenable[0]);
  addCommands({
    id: COMMAND_IDS.reopenClosedTab,
    title: message("command.reopen_closed_tab"),
    detail: reopen_label ? `${reopen_label.name} · ${reopen_label.host}` : undefined,
    category: message("command.category_view"),
    keywords: ["undo", "restore", "tab"],
    enabled: canChangeWorkspaceTabs() && !!reopen_label,
    keybinding: keybindings.bindings.get(COMMAND_IDS.reopenClosedTab),
    focusTerminalAfterRun: false,
    isEnabled: ({ tab_key }) => canChangeWorkspaceTabs() &&
      reopenable.some(({ entry }) => tab_key === undefined || entry.tab_key === tab_key),
    run: (args) => reopenClosedTab(args?.tab_key),
  });
  addCommands({
    id: COMMAND_IDS.showArchives,
    title: message("archive.title"),
    detail: t("archive.description"),
    category: message("command.category_session"),
    keywords: ["archive", "history", "scrollback", "output"],
    enabled: workspace.ready,
    keybinding: keybindings.bindings.get(COMMAND_IDS.showArchives),
    focusTerminalAfterRun: false,
    run: () => {
      if (!paletteOpen) rememberQuickNavigationOrigin();
      setArchivesOpen(true);
    },
  });
  addCommands({
    id: COMMAND_IDS.updateComponents,
    category: message("command.category_app"),
    title: message("shell.update_components"),
    detail: t("shell.update_components_detail"),
    keywords: ["bundle", "install", "sync", "upgrade", "ctld", "ctmuxd"],
    enabled: workspace.ready,
    keybinding: keybindings.bindings.get(COMMAND_IDS.updateComponents),
    focusTerminalAfterRun: false,
    run: (args) => {
      const target = args?.target_key ? connectionTargets.find((target) => targetKey(target) === args.target_key) : activeTab?.target;
      setPaletteOpen(false);
      setComponentUpdateContext(target ? { targets: [target] } : {});
    },
  });
  addCommands({
    id: COMMAND_IDS.about,
    category: message("command.category_app"),
    title: message("command.category_about"),
    detail: t("shell.about_detail"),
    keywords: ["version", "protocol", "ctld", "ctmuxd", "ctl-taskd", "update", "restart"],
    enabled: workspace.ready,
    keybinding: keybindings.bindings.get(COMMAND_IDS.about),
    focusTerminalAfterRun: false,
    run: () => setUtilityPage("about"),
  });
  addCommands({
    id: COMMAND_IDS.credentials,
    category: message("command.category_app"),
    title: message("command.category_credentials"),
    detail: t("shell.credentials_detail"),
    keywords: ["keychain", "password", "passphrase", "ssh", "vpn", "forget"],
    enabled: workspace.ready,
    keybinding: keybindings.bindings.get(COMMAND_IDS.credentials),
    focusTerminalAfterRun: false,
    run: () => setUtilityPage("credentials"),
  });
  const notificationPane = (owner?: string) => {
    if (!workspace.ready || workspace.isClosing() || daemonRestartBlocksInteractions()) return null;
    const location = attachmentNotifications.location(owner);
    if (!location || !attachment.session_keys.has(location.session_key)) return null;
    return workspace.viewRef.current.tabs.some((tab) => sessionKey(tab) === location.session_key)
      ? location
      : null;
  };

  addCommands({
    id: COMMAND_IDS.showNotifications,
    category: message("command.category_view"),
    title: message("shell.show_notifications"),
    enabled: true,
    keybinding: keybindings.bindings.get(COMMAND_IDS.showNotifications),
    focusTerminalAfterRun: false,
    run: () => notifications.setCenterOpen(true),
  }, {
    id: INTERNAL_COMMAND_IDS.showNotificationPane,
    category: message("command.category_session"),
    title: message("notifications.show_pane"),
    enabled: false,
    visibleInPalette: false,
    focusTerminalAfterRun: false,
    isEnabled: (args) => notificationPane(args.value) !== null,
    run: (args) => {
      const location = notificationPane(args?.value);
      if (!location || !attachment.selectExisting(location.session_key)) return;
      revealTab(location.session_key);
      setPaneFocusRequest({ ...location });
    },
  }, {
    id: COMMAND_IDS.recoverSessionComponents,
    category: message("command.category_session"),
    title: message("shell.recover_components"),
    enabled: false,
    visibleInPalette: false,
    focusTerminalAfterRun: false,
    isEnabled: (args) => !daemonRestartBlocksInteractions() && !!attachmentNotifications.recoverySession(args.value),
    run: (args) => {
      const session = attachmentNotifications.recoverySession(args?.value);
      if (!session) return;
      if (session.target.kind === "ssh") setComponentUpdateContext({ targets: [session.target] });
      else if (session.target.kind === "local") requestDaemonRestart();
    },
  }, {
    id: COMMAND_IDS.reconnectNotificationAttachment,
    allow_concurrent: true,
    category: message("command.category_session"),
    title: message("shell.reconnect_notification"),
    enabled: false,
    visibleInPalette: false,
    focusTerminalAfterRun: false,
    isEnabled: (args) => !daemonRestartBlocksInteractions() && attachmentNotifications.canReconnect(args.value),
    run: (args) => attachmentNotifications.reconnect(args?.value),
  }, {
    id: COMMAND_IDS.refreshTasks,
    category: message("command.category_tasks"),
    title: message("shell.refresh_tasks"),
    enabled: workspace.ready && !taskWorkspace.busy && !taskWorkspace.loading,
    keybinding: keybindings.bindings.get(COMMAND_IDS.refreshTasks),
    focusTerminalAfterRun: false,
    run: taskWorkspace.refresh,
  }, {
    id: COMMAND_IDS.openTask,
    category: message("command.category_tasks"),
    title: message("shell.view_task"),
    enabled: false,
    visibleInPalette: false,
    focusTerminalAfterRun: false,
    isEnabled: (args) => workspace.ready && taskWorkspace.tasks.some((task) => task.task_id === args.value),
    run: (args) => {
      const task = taskWorkspace.tasks.find((task) => task.task_id === args?.value);
      if (task) selectManagedTask(task);
    },
  });
  addCommands({
    id: COMMAND_IDS.restartTaskDaemon,
    category: message("command.category_tasks"),
    title: message("shell.restart_task_daemon"),
    detail: t("shell.restart_task_daemon_detail"),
    enabled: workspace.ready && !taskWorkspace.busy,
    keybinding: keybindings.bindings.get(COMMAND_IDS.restartTaskDaemon),
    focusTerminalAfterRun: false,
    run: () => {
      workspace.update("sidebar_view", "tasks");
      return taskWorkspace.restartDaemon();
    },
  });
  addCommands({
    id: "task.new",
    category: message("command.category_tasks"),
    title: message("shell.new_task_definition"),
    enabled: workspace.ready && !taskWorkspace.busy,
    focusTerminalAfterRun: false,
    run: taskWorkspace.newDefinition,
  });
  for (const action of ["start_task", "stop_task", "restart_task"] as const) {
    addCommands({
      id: `task.${action}`,
      category: message("command.category_tasks"),
      title:
        action === "start_task"
          ? message("shell.start_task")
          : action === "stop_task"
            ? message("shell.stop_task")
            : message("shell.restart_task"),
      enabled:
        !!taskWorkspace.activeTask &&
        !taskWorkspace.busy &&
        (action === "start_task"
          ? !taskWorkspace.activeTask.active_run
          : action === "stop_task"
            ? !!taskWorkspace.activeTask.active_run
            : true),
      focusTerminalAfterRun: false,
      run: () => {
        if (taskWorkspace.activeTask)
          void taskWorkspace.action(taskWorkspace.activeTask, action);
      },
    });
  }
  const shortcutLabel = (id: string) => {
    const binding = keybindings.bindings.get(id);
    return binding ? formatKeybinding(binding, shortcutPlatform) : "";
  };
  const paletteShortcutLabel = shortcutLabel(COMMAND_IDS.showPalette);
  const switch_tab_shortcut_label = shortcutLabel(COMMAND_IDS.switchTab);
  const closeShortcutLabel = shortcutLabel(COMMAND_IDS.close);
  const confirmation_session = confirmation
    ? sessions.find((session) => sessionKey(session) === confirmation.session_key)
    : undefined;
  const dialogOpen = component_update_context !== null || archives_open ||
    about_dialog_open || credentials_dialog_open ||
    vpn.editor !== null ||
    taskWorkspace.editorId !== null ||
    portSelection !== null ||
    keybindingsOpen ||
    newShellOpen ||
    session_import !== null ||
    pending_rename !== null ||
    confirmation !== null ||
    hostFlow !== null ||
    addHostOpen || connectPicker !== null || methodDraft !== null || hostSettingsId !== null ||
    daemonRestartConfirmationPending;
  useEffect(() => {
    if (recent_tabs_open && (dialogOpen || workspace.closing)) {
      quick_navigation_origin.current = null;
      setRecentTabsOpen(false);
    }
    if (dialogOpen || workspace.closing) {
      setPanePickerOrigin(null);
      setPaneTermination(null);
    }
  }, [dialogOpen, recent_tabs_open, workspace.closing]);

  useManualReconnectHandler((target, signal) => {
    if (signal.aborted || workspace.isClosing() || !workspace.ready) return Promise.resolve(false);
    if (dialogOpen || hostFlowRef.current || manualReconnectFlow.current || daemonRestartBlocksInteractions()) {
      return Promise.reject({ code: "manual_reconnect_busy", message: t("shell.finish_dialog") });
    }
    return new Promise<boolean>((resolve) => {
      const id = ++nextManualReconnectId.current;
      let settled = false;
      const finish = (connected: boolean) => {
        if (settled) return;
        settled = true;
        signal.removeEventListener("abort", abort);
        if (manualReconnectFlow.current?.id === id) manualReconnectFlow.current = null;
        if (hostFlowRef.current?.manual_reconnect_id === id) setHostFlow(null);
        resolve(connected && !signal.aborted);
      };
      const abort = () => finish(false);
      manualReconnectFlow.current = { id, signal, finish };
      signal.addEventListener("abort", abort, { once: true });
      if (signal.aborted) finish(false);
      else setHostFlow({ target, manual_reconnect_id: id });
    });
  });

  useLayoutEffect(() => {
    dispatcher.update(
      commands.map((command) => ({
        ...command,
        run: (args) => {
          if (!command.keepPaletteOpen) setPaletteOpen(false);
          if (command.id !== COMMAND_IDS.restartDaemon) cancelDaemonRestart();
          if (utility_page && command.focusTerminalAfterRun !== false) setUtilityPage(null);
          const onFailure = (failure: unknown) => notifyFailure(
            command.title_text ? message("shell.command_failed_named", { title: command.title_text }) : message("shell.command_failed"),
            command.category_text ?? message("command.category_commands"), failure, undefined, command.id,
          );
          let result: ReturnType<AppCommand["run"]>;
          try { result = command.run(args); }
          catch (failure) { onFailure(failure); return; }
          if (command.focusTerminalAfterRun !== false) deferTerminalFocus();
          return result instanceof Promise
            ? result.catch(onFailure)
            : result;
        },
      })),
      workspace.ready && !workspace.closing && keybindings.ready && !dialogOpen && !recent_tabs_open && !pane_prompt_open && !preview_focused,
      (error) => notifyFailure(message("shell.command_failed"), message("command.category_commands"), error),
    );
  });

  function executeCommandById(commandId: string, args?: CommandArguments) {
    dispatcher.execute(commandId, args);
  }
  const executeCommand = (command: AppCommand) =>
    executeCommandById(command.id);

  const handleTerminalInput = useCallback(
    (...args: Parameters<typeof attachment.handleInput>) => {
      if (!utility_page && !dialogOpen && !quick_navigation_open && !daemonRestartBlocksInteractions()) {
        attachment.handleInput(...args);
      }
    },
    [attachment, utility_page, daemonRestartBlocksInteractions, dialogOpen, quick_navigation_open],
  );

  function resumeActivePane() {
    if (shell_visible && activeTabKey) setPaneFocusRequest({ session_key: activeTabKey, active_pane: true });
    else if (!utility_page) deferTerminalFocus();
  }

  function dismissPalette() {
    setPaletteOpen(false);
    cancelDaemonRestart();
    resumeActivePane();
  }

  function canChangeWorkspaceTabs() {
    return workspace.ready && !workspace.isClosing() && !daemonRestartBlocksInteractions();
  }

  function tabPinState(key: string | null) {
    const current = workspace.viewRef.current;
    if (!key || isClosingTab(key) || !canChangeWorkspaceTabs() || !workspaceTabOrder(current).includes(key)) return null;
    return current.pinned_tab_keys.includes(key);
  }

  function workspaceTabMove(key: string | null, direction: -1 | 1) {
    if (!key || isClosingTab(key) || !canChangeWorkspaceTabs()) return null;
    const current = workspace.viewRef.current;
    return tabMovePlacement(workspaceTabOrder(current), key, direction, current.pinned_tab_keys);
  }

  function moveWorkspaceTab(key: string, placement: TabPlacement) {
    if (!canChangeWorkspaceTabs() || isClosingTab(key)) return;
    workspace.update("tab_order", (order) => {
      const current = workspace.viewRef.current;
      const open_order = workspaceTabOrder(current);
      const next = reorderTab(open_order, key, placement, current.pinned_tab_keys);
      // A drop on its original slot needs no workspace write.
      return next === open_order ? order : next;
    });
  }

  function closeTaskTab(key: string) {
    if (workspace.viewRef.current.task_tabs.some((tab) => workspaceTabKey(tab) === key)) return closeOpenTabs([key]);
  }

  function closeTabGroup(anchor_key: string, scope: TabCloseScope, requested: readonly string[]) {
    const view = workspace.viewRef.current;
    const shown = new Set(requested);
    const eligible = tabCloseTargets(workspaceTabOrder(view), anchor_key, view.pinned_tab_keys, scope);
    return closeOpenTabs(eligible.filter((key) => shown.has(key)), anchor_key);
  }

  async function closeOpenTabs(keys: readonly string[], anchor_key?: string) {
    if (!canChangeWorkspaceTabs() || (anchor_key && isClosingTab(anchor_key))) return;
    const view = workspace.viewRef.current;
    const shells = new Set(view.tabs.map(sessionKey));
    const tasks = new Set(view.task_tabs.map(workspaceTabKey));
    const targets = keys.filter((key) => (tasks.has(key) || shells.has(key)) &&
      !closingSessionKeysRef.current.has(key) && !dismissingSessions.current.has(key) && !isClosingTab(key));
    const pending = reserveTabs(targets);
    if (!pending) return;
    const epoch = daemonEpochRef.current;
    const closed = new Map<string, boolean>();
    try {
      // Leave the active pane connected until the other archive writes finish,
      // then publish one selection and one workspace edit.
      const active = view.active_tab_key;
      const order = targets.filter((key) => key !== active);
      if (active && targets.includes(active)) order.push(active);
      for (const key of order) {
        if (!pending.owns(key)) continue;
        if (tasks.has(key)) {
          closed.set(key, false);
          continue;
        }
        const session = tabsRef.current.find((tab) => sessionKey(tab) === key);
        if (!session) continue;
        const { state, states } = attachmentRef.current;
        const { target, was_attached } = tabCloseSource(session, [state, ...states]);
        const layout = archived_layouts.current.get(key);
        try {
          await attachment.closeSession(session);
          if (!pending.owns(key)) continue;
          await sessionCache({
            kind: "archive", host_key: targetKey(session.target), session_id: session.session_id,
            reason: t("shell.tab_closed"), layout, target,
          });
          closed.set(key, was_attached);
        } catch (failure) {
          if (pending.owns(key)) notifyFailure(
            message("shell.tab_close_failed", { name: session.name }), message("command.category_view"), failure,
          );
        }
      }
      for (const key of closed.keys()) if (!pending.owns(key)) closed.delete(key);
    } finally {
      pending.release();
    }
    // Commit immediately, without holding the closed keys during a slow
    // connection to the surviving tab. The window now waits on the writer.
    const entries = captureClosedWorkspaceTabs(workspace.viewRef.current, closed);
    if (entries.length) return finishTabClose(entries.map((entry) => entry.tab_key), epoch, anchor_key, entries)
      .catch((failure) => notifyFailure(message("shell.command_failed"), message("command.category_view"), failure));
  }

  function describeClosedTab(candidate: ReopenableTab) {
    const { tab_key, position } = candidate.entry;
    const pinned = !!position.pinned;
    if (candidate.kind === "session") {
      const { name, target } = candidate.session;
      const host = target.kind === "local" ? t("shell.local")
        : workspace.hosts.find((item) => item.host_id === target.host_id)?.name ?? targetLabel(target, locale);
      const shell = displayedSessionShellStates.get(tab_key);
      const directory = shell && displayWorkingDirectory(shell);
      return { tab_key, kind: target.kind, pinned, name, host, directory };
    }
    const { tab } = candidate.entry;
    const name = managedTaskFor(taskWorkspace.tasks, tab)?.definition.name ?? t("shell.saved_task");
    const host = tab.host_id === "local" ? t("shell.local")
      : workspace.hosts.find((item) => item.host_id === tab.host_id)?.name ?? tab.host_id;
    return { tab_key, kind: candidate.kind, pinned, name, host };
  }

  async function reopenClosedTab(tab_key?: string) {
    if (!canChangeWorkspaceTabs()) return;
    const current = workspace.viewRef.current;
    const candidate = nextClosedTab(current, current.closed_tabs, tab_key);
    if (!candidate) return;
    const { entry } = candidate;
    const opened = candidate.kind === "session"
      ? openSessionTab(candidate.session, entry.position)
      : taskWorkspace.open(candidate.entry.tab, entry.position);
    if (!opened) return;
    quick_navigation_origin.current = null;
    setPaletteOpen(false);
    setUtilityPage(null);

    if (candidate.kind === "session") {
      const { session } = candidate;
      const target = session.target;
      const can_attach = candidate.entry.was_attached &&
        (target.kind !== "ssh" || hostConnections.isConnected(target));
      if (can_attach) {
        await attachment.connect(session, { exact_session_id: true });
        return;
      }
      showSavedShellTab(session);
    }
    focusSelectedWorkspaceTab();
  }

  function canRenameSession(key?: string) {
    return renameCandidate(key) !== null;
  }

  function renameCandidate(key = activeTabKeyRef.current) {
    if (!key || !workspace.ready || workspace.isClosing() || daemonRestartBlocksInteractions()) return null;
    const current = workspace.viewRef.current;
    const session = current.tabs.find((item) => sessionKey(item) === key)
      ?? current.sessions.find((item) => sessionKey(item) === key);
    if (!session || sessionHasEnded(session) || sessionNeedsConnection(session, hostConnections.isPaused(session.target)) ||
        (session.target.kind === "local" && managed_session_ids.has(session.session_id))) return null;
    return session;
  }

  async function submitSessionRename(original: SessionSummary, name: string) {
    const key = sessionKey(original);
    const session = renameCandidate(key);
    if (!session || !sameSshEndpoint(original.target, session.target)) {
      throw new LocalizedError("session.rename_unavailable");
    }
    const isCurrent = captureDaemonOperation(session.target);
    renaming_ref.current = true;
    try {
      const confirmed = await renameSession({ target: session.target, session_id: session.session_id, name });
      const current = renameCandidate(key);
      if (!isCurrent() || !current || !sameSshEndpoint(session.target, current.target) ||
          sessionKey(confirmed) !== key) {
        throw new LocalizedError("session.rename_unavailable");
      }
      // Inspections started before the daemon confirmed the rename may still
      // carry the old name. Update both workspace projections by the same ID.
      refreshGuardRef.current.recordMutation();
      setSessions((items) => {
        const next = updateSessionName(items, key, confirmed.name);
        sessionsRef.current = next;
        return next;
      });
      setTabs((items) => {
        const next = updateSessionName(items, key, confirmed.name);
        tabsRef.current = next;
        return next;
      });
    } finally {
      renaming_ref.current = false;
    }
  }

  function rememberQuickNavigationOrigin() {
    cancelDeferredFocus();
    const focused = document.activeElement;
    quick_navigation_origin.current = focused instanceof HTMLElement && focused !== document.body ? focused : null;
  }

  function dismissRecentTabs() {
    setRecentTabsOpen(false);
    restoreQuickNavigationOrigin();
  }

  function restoreQuickNavigationOrigin(fallback = resumeActivePane) {
    const origin = quick_navigation_origin.current;
    quick_navigation_origin.current = null;
    deferFocus(() => {
      if (origin?.isConnected && !origin.closest("[hidden], [inert]")) {
        origin.focus({ preventScroll: true });
        if (document.activeElement === origin) return;
      }
      fallback();
    });
  }

  function revealTab(key: string) {
    activeTabKeyRef.current = key;
    setActiveTabKey(key);
    setUtilityPage(null);
  }

  function focusSelectedWorkspaceTab() {
    deferFocus(focusSelectedTabTitle);
  }

  // A task tab and the terminal it owns have different keys. Explicit
  // selection can also reveal the pane underneath About or Credentials.
  const resume_current_pane = (attachment.state.phase === "attached" || isRetainedPane(attachment.state)) &&
    attachedSessionKey && attachedSessionKey === attachment.selected_session_key &&
    (attachedSessionKey === activeTabKey || interactive_task_tab_keys.get(attachedSessionKey) === activeTabKey)
    ? () => setPaneFocusRequest({ session_key: attachedSessionKey, active_pane: true })
    : undefined;
  const focus_visible_pane = show_terminal ? resume_current_pane : undefined;
  const return_from_sidebar = activeTabKey && !utility_page && !dialogOpen && !quick_navigation_open &&
    canChangeWorkspaceTabs() ? focus_visible_pane ?? focusSelectedTabTitle : undefined;

  function toggleSidebar() {
    setFocusRequested(false);
    setSidebarVisible(!show_sidebar);
    // Focus Mode and Show active session can change visibility temporarily.
    // Only a deliberate toggle chooses the layout for the next window.
    savePreference(sidebar_hidden_key, show_sidebar ? "true" : null);
    // Leave a typing terminal alone. Other controls can disappear when the
    // sidebar, Focus Mode toolbar or start screen changes.
    if (!paletteOpen) {
      const origin = document.activeElement;
      if (!origin || origin === document.body || origin.closest(".terminal-container")) return;
      rememberQuickNavigationOrigin();
    }
    restoreQuickNavigationOrigin(() => {
      if (focus_visible_pane) focus_visible_pane();
      else if (activeTabKey && !utility_page) focusSelectedTabTitle();
      else document.getElementById("workspace-sidebar-toggle")?.focus({ preventScroll: true });
    });
  }

  function selectShellTab(session: SessionSummary) {
    const key = sessionKey(session);
    if (!canChangeWorkspaceTabs() || !canSelectTab(key)) return;
    setUtilityPage(null);
    // A manual disconnect still allows offline navigation. Only Connect host
    // should resume SSH for a paused host.
    if (hostConnections.isPaused(session.target)) {
      if (key !== activeTabKeyRef.current && !openSessionTab(session)) return;
      setPaneFocusRequest(null);
      if (!saved_tab || key !== sessionKey(saved_tab)) showSavedShellTab(session);
      focusSelectedWorkspaceTab();
      return;
    }
    if (key === activeTabKey && resume_current_pane && observed_session &&
      sameSshEndpoint(observed_session.target, session.target)) {
      return resume_current_pane();
    }
    return activateTab(session, { exact_session_id: true });
  }

  function selectManagedTask(task: ManagedTask) {
    selectTaskTab({ kind: "task", host_id: "local", task_id: task.task_id });
  }

  function selectTaskTab(tab: TaskTab) {
    const key = workspaceTabKey(tab);
    if (!canChangeWorkspaceTabs() || !canSelectTab(key)) return;
    browsed_task_key.current = null;
    setUtilityPage(null);
    if (key === activeTabKey) return resume_current_pane?.();
    const task = managedTaskFor(taskWorkspace.tasks, tab);
    if (task) taskWorkspace.openTask(task);
    else taskWorkspace.open(tab);
  }

  // Browsing changes which open tab is visible. Starting or retrying an SSH
  // connection belongs to an explicit activation of the tab or its Connect action.
  function browseWorkspaceTab(key: string, focus: "strip" | "content") {
    if (!canChangeWorkspaceTabs() || !canSelectTab(key)) return false;
    const current = workspace.viewRef.current;
    if (current.active_tab_key === key && !utility_page) return false;
    const shell = current.tabs.find((tab) => sessionKey(tab) === key);
    if (!shell && !current.task_tabs.some((tab) => workspaceTabKey(tab) === key)) return false;
    browsed_task_key.current = !shell && focus === "strip" ? key : null;
    revealTab(key);
    const attached = shell && attachment.selectExisting(key);
    if (shell && !attached) showSavedShellTab(shell);
    setPaneFocusRequest(attached && focus === "content" ? { session_key: key, active_pane: true } : null);
    if (!attached && focus === "content") focusSelectedWorkspaceTab();
    return true;
  }

  function selectRecentTab(key: string) {
    if (!browseWorkspaceTab(key, "content")) {
      dismissRecentTabs();
      return;
    }
    quick_navigation_origin.current = null;
    setRecentTabsOpen(false);
  }

  const tab_actions = {
    palette_shortcut_label: paletteShortcutLabel,
    switch_tab_shortcut_label,
    can_switch_tab: can_switch_tab && keybindings.ready && !preview_focused,
    unseen_output_keys,
    execute_command: executeCommandById,
  };
  const focus_shortcut = shortcutLabel(COMMAND_IDS.toggleFocusMode);
  return (
      <CommandProvider
        value={{ dispatcher, keybinding: (id) => keybindings.bindings.get(id) }}
      >
        <CommandBindings platform={shortcutPlatform} />
        <div className="workbench">
          {workspace.load_error ? <section className="workspace-load-error" aria-label={t("shell.workspace_load_region")}>
            <h2>{t("shell.workspace_loading_failed")}</h2>
            <InlineFeedback action={{ label: t("shell.retry_loading"), on_click: workspace.retryLoad }}>{formatText(workspace.load_error)}</InlineFeedback>
          </section> : null}
          <main
            hidden={!!workspace.load_error}
            className={`app-shell${show_sidebar ? "" : " sidebar-collapsed"}`}
            inert={
              !workspace.ready || workspace.closing || dialogOpen || quick_navigation_open
            }
          >
            <WorkspaceSidebar
              hidden={!show_sidebar}
              on_about={() => executeCommandById(COMMAND_IDS.about)}
              about_open={utility_page === "about"}
              on_credentials={() => executeCommandById(COMMAND_IDS.credentials)}
              credentials_open={utility_page === "credentials"}
              on_keybindings={() => executeCommandById(COMMAND_IDS.configureKeybindings)}
              selected={workspace.sidebar_view}
              on_return_to_tab={return_from_sidebar}
              onSelect={(view) => {
                setUtilityPage(null);
                workspace.update("sidebar_view", view);
              }}
              vpn={<VpnSidebar model={vpn} tabs={tabs} hosts={workspace.hosts} gateways={workspace.ssh_gateways}
                forwards={workspace.port_forwards} reveal={vpn_reveal} on_reveal={() => setVpnReveal(null)} />}
              vpn_state={vpn.status_loaded ? vpn_activity.state : undefined}
              vpn_active_count={vpn_activity.active_count}
              vpn_status_stale={vpn.status_stale}
              vpn_inventory_incomplete={vpn_activity.inventory_incomplete}
              tasks={<TaskSidebar model={taskWorkspace} on_select={selectTaskTab} definitions={taskWorkspace.definitions}
                hosts={workspace.hosts} references={workspace.task_references} />}
              running_task_count={taskWorkspace.tasks.filter((task) => !!task.active_run).length}
              sessions={
                <SessionSidebar
                  ordering={sidebarOrder}
                  list_ref={session_list}
                  on_archives={() => dispatcher.execute(COMMAND_IDS.showArchives)}
                  targets={sidebarTargets}
                  hosts={workspace.hosts}
                  host_colors={workspace.host_colors}
                  color_picker_disabled={!show_sidebar || !workspace.ready || workspace.closing}
                  on_host_color_change={(host_id, color) => {
                    void workspace.replaceView((view) => updateHostColor(view, host_id, color))
                      .catch(() => {});
                  }}
                  connectableHostKeys={connectableHostKeys}
                  hostConnections={hostConnections.statuses}
                  isHostPaused={hostConnections.isPaused}
                  attachmentStates={attachment_states}
                  onDisconnectHost={(target) => {
                    void hostConnections.disconnect(target).catch((failure) => notifyFailure(message("shell.disconnect_host_failed"), message("command.category_hosts"), failure));
                  }}
                  targetErrors={targetErrors}
                  sessions={sessions}
                  interactiveTasks={taskWorkspace.tasks}
                  shellStates={displayedSessionShellStates}
                  session_layouts={session_layouts.layouts}
                  selectedSessionKey={activeTabKey}
                  on_return_to_tab={return_from_sidebar}
                  unseen_output_keys={unseen_output_keys}
                  openTabKeys={open_tab_keys}
                  pinned_tab_keys={pinned_tab_keys}
                  on_set_tab_pinned={canChangeWorkspaceTabs() ? (key, pinned) =>
                    executeCommandById(pinned ? COMMAND_IDS.pinTab : COMMAND_IDS.unpinTab, { session_key: key })
                    : undefined}
                  loading={loading || !workspace.ready}
                  list_error={listError === null ? null : formatText(listError)}
                  on_retry={() => { void refresh(); }}
                  creating={creating}
                  closingSessionKeys={closingSessionKeys}
                  closingTabKeys={closingTabKeys}
                  onRefresh={() => executeCommandById(COMMAND_IDS.refreshSessions)}
                  onSelect={(session) =>
                    executeCommandById(COMMAND_IDS.selectSession, {
                      session_key: sessionKey(session),
                    })
                  }
                  onNewShell={(target) => executeCommandById(COMMAND_IDS.newShell, target ? { target_key: targetKey(target) } : undefined)}
                  onDisconnect={(session) =>
                    executeCommandById(COMMAND_IDS.disconnect, {
                      session_key: sessionKey(session),
                    })
                  }
                  onRequestClose={(session) =>
                    executeCommandById(COMMAND_IDS.close, {
                      session_key: sessionKey(session),
                    })
                  }
                  can_rename={canRenameSession}
                  folder_actions={folderActions}
                  on_rename={(session) =>
                    executeCommandById(COMMAND_IDS.renameSession, { session_key: sessionKey(session) })
                  }
                  onForget={(session) =>
                    executeCommandById(COMMAND_IDS.forgetSession, {
                      session_key: sessionKey(session),
                    })
                  }
                  onSelectTask={selectManagedTask}
                  onCloseTaskTab={canChangeWorkspaceTabs() ? closeTaskTab : undefined}
                  onStopTask={taskWorkspace.busy ? undefined : (task) => void taskWorkspace.action(task, "stop_task")}
                  onAddExisting={(target) =>
                    executeCommandById(COMMAND_IDS.addExistingSession, target ? { target_key: targetKey(target) } : undefined)
                  }
                  onAddHost={() => executeCommandById(COMMAND_IDS.addHost)}
                  onChooseHost={connectableTargets.length > 0
                    ? () => executeCommandById(COMMAND_IDS.connectHost)
                    : undefined}
                  onHostSettings={(target) => {
                    executeCommandById(COMMAND_IDS.configureHost, { target_key: targetKey(target) });
                  }}
                  onConnectHost={(target) =>
                    executeCommandById(COMMAND_IDS.connectHost, {
                      target_key: targetKey(target),
                    })
                  }
                  onPortForward={(target) =>
                    executeCommandById(COMMAND_IDS.managePortForwards, {
                      target_key: targetKey(target),
                    })
                  }
                />
              }
              ports={
                <PortForwardingSidebar
                  model={portControls}
                  onAddHost={openAddHost}
                  onOpen={managePortForwards}
                  onNew={(target) => {
                    const preferred = activeTab && activeTab.target.kind !== "local" ? activeTab.target : undefined;
                    const host = target ?? preferred ?? portControls.targets[0];
                    if (host) managePortForwards(host, undefined, "new");
                  }}
                />
              }
            />
            <div className="workspace-main">
              {!focus_mode && <WorkspaceTabs
                on_resume={focus_visible_pane}
                can_rename={canRenameSession}
                folder_actions={folderActions}
                {...tab_actions}
                sidebar_visible={sidebar_visible}
                sidebar_shortcut_label={shortcutLabel(COMMAND_IDS.toggleSidebar)}
                on_toggle_sidebar={toggleSidebar}
                on_browse={(key) => browseWorkspaceTab(key, "strip")}
                tabs={tabs}
                hosts={workspace.hosts}
                attachment_states={attachment_states}
                host_colors={workspace.host_colors}
                task_tabs={workspace.task_tabs}
                tasks={taskWorkspace.tasks}
                tab_order={workspace.tab_order}
                pinned_tab_keys={workspace.pinned_tab_keys}
                on_toggle_pin={canChangeWorkspaceTabs() ? (key) => {
                  const pinned = tabPinState(key);
                  if (pinned !== null) workspace.setTabPinned(key, !pinned);
                } : undefined}
                on_reorder={canChangeWorkspaceTabs()
                  ? (key, anchor_key, side) => moveWorkspaceTab(key, { anchor_key, side })
                  : undefined}
                on_close_group={canChangeWorkspaceTabs() ? closeTabGroup : undefined}
                closing_tab_keys={pending_tab_keys}
                on_open_task={selectTaskTab}
                on_close_task={closeTaskTab}
                shellStates={displayedTabShellStates}
                session_layouts={session_layouts.layouts}
                zoomed_session_keys={session_layouts.zoomed_session_keys}
                activeSessionKey={activeTabKey}
                launch_source={launch_source}
                get_recently_closed={() => reopenable.map(describeClosedTab)}
              />}
              <TerminalWorkspaceCanvas
                live_grid_size={live_grid_size}
                fitted_size={grid_fit?.enabled ? grid_fit.size : undefined}
                center_canvas={viewport_mode !== "resize"}
                start_view={saved_tab ? (
                  <SavedSession
                    session={saved_tab}
                    host={saved_host}
                    manually_disconnected={saved_connection?.manually_disconnected}
                    on_return_to_tab={focusSelectedTabTitle}
                    is_connected={hostConnections.isConnected}
                    connectable_host_keys={connectableHostKeys}
                    directory={directoryField(activeShellState, locale, sessionHasEnded(saved_tab))}
                    can_review_folder={!!folderForSession(saved_tab)?.can_review}
                    dispatcher={dispatcher}
                  />
                ) : show_start ? (
                  <EmptyWorkspace
                    recently_closed={reopenable.map(describeClosedTab)}
                    sessions_visible={show_sidebar && workspace.sidebar_view === "sessions"}
                    reopen_shortcut={shortcutLabel(COMMAND_IDS.reopenClosedTab)}
                    sessions={sessions}
                    connectable_host_keys={connectableHostKeys}
                    hosts={workspace.hosts}
                    shell_states={displayedSessionShellStates}
                    dispatcher={dispatcher}
                  />
                ) : null}
                hidden={utility_page !== null}
                interactions_blocked={dialogOpen || quick_navigation_open || workspace.closing}
                input_blocked={daemonRestartBlocksInteractions()}
                shortcuts_ready={keybindings.ready}
                task_workspace={taskWorkspace}
                selected_session_key={attachment.selected_session_key}
                focus_request={pane_focus_request}
                pane_management={{
                  views: session_layouts.views,
                  on_close: paneUndo.remember,
                  on_empty: removeEmptySession,
                }}
                pane_termination={{
                  pending: pane_termination,
                  show: setPaneTermination,
                  dismiss: () => setPaneTermination(null),
                }}
                pane_picker={{
                  origin: pane_picker_origin,
                  show: setPanePickerOrigin,
                  dismiss: (focus) => {
                    setPanePickerOrigin(null);
                    if (focus) setPaneFocusRequest(focus);
                  },
                }}
                attachment={attachment}
                renderer={renderer}
                controls_container={pane_controls_host}
                prefix_settings={{ document: keybindings.document, bindings: keybindings.bindings, platform: shortcutPlatform }}
                on_command={executeCommandById}
                on_view={session_layouts.observeView}
                on_live_output={onTerminalOutput}
                on_focused_pane={setFocusedPane}
                on_pane_commands={setPaneCommands}
                on_promoted={rememberPromotedSession}
                on_dismiss={dismissSession}
                on_input={handleTerminalInput}
                on_ready={setRenderer}
              />
            {paneUndo.notice}
            <CredentialsPage
              visible={utility_page === "credentials"}
              targets={credential_targets}
              on_close={() => { setUtilityPage(null); deferTerminalFocus(); }}
              on_dialog_change={setCredentialsDialogOpen}
              on_manage_vpn={(connection_id) => {
                setUtilityPage(null);
                setFocusRequested(false);
                setSidebarVisible(true);
                workspace.update("sidebar_view", "vpn");
                setVpnReveal(connection_id ? { connection_id } : null);
                void vpn.refresh();
              }}
            />
            <AboutPage
              remote_targets={connectionTargets}
              visible={utility_page === "about"}
              on_close={() => { setUtilityPage(null); deferTerminalFocus(); }}
              on_dialog_change={setAboutDialogOpen}
              execute_action={executeAboutAction}
              on_restarted={(preflight, succeeded) => {
                if (preflight.component === "ctl-taskd") return void taskWorkspace.refresh();
                void vpn.refresh();
                void hostConnections.refresh();
                if (succeeded && preflight.component === "ctld" && preflight.location === "local" && preflight.action === "restart") {
                  void portForwarding.restoreAll();
                } else {
                  void portForwarding.refreshAll();
                }
              }}
            />
            </div>
          </main>
          <StatusBar
            on_resume={focus_visible_pane ?? (saved_tab && !utility_page ? focusSelectedTabTitle : undefined)}
            viewport_mode={viewport_mode}
            grid_fit={grid_fit}
            folder_actions={shell_visible && activeTab ? folderActions(activeTab) : undefined}
            folder_copy_result={folder_copy.result}
            details_ref={session_details}
            details_shortcut={shortcutLabel(COMMAND_IDS.sessionDetails)}
            state={{ ...resize_display_state, shell_state: status_shell }}
            session_state={attachment.session_state}
            secondary={secondary}
            focused_terminal_id={focused_pane?.terminal_id}
            show_terminal={show_terminal}
            focus_session_name={focus_mode ? activeTab?.name : undefined}
            context_label={utility_page === "about" ? t("command.category_about")
              : utility_page === "credentials" ? t("command.category_credentials")
              : saved_tab ? t(terminalTabStatus(saved_tab).label_id) : t("command.category_tasks")}
            inert={dialogOpen || quick_navigation_open || workspace.closing}
          >
            {workspace.close_blocked && workspace.closeBlockedRef.current()
              ? <span className="status-item" role="status">{t("shell.wait_before_close")}</span>
              : closingTabKeys.size > 1
                ? <span className="status-item" role="status">{t("shell.closing_tabs", { count: closingTabKeys.size })}</span>
                : workspace.saving && <span className="status-item" role="status">{t("shell.workspace_saving")}</span>}
            {restartingDaemon || taskWorkspace.daemonStatus === "restarting" ? <span className="status-item" role="status">{restartingDaemon ? t("shell.restarting_daemon") : t("tasks.daemon_restarting")}</span> : null}
            {shell_visible && <div className="status-focus-actions">
              {focus_mode && <WorkspaceTabActions {...tab_actions} />}
              <button
                type="button"
                className={focus_mode ? "exit-focus-mode" : undefined}
                aria-label={t(focus_title)}
                title={focus_shortcut ? t("tabs.switcher_shortcut", { title: t(focus_title), shortcut: focus_shortcut }) : t(focus_title)}
                disabled={!keybindings.ready || preview_focused}
                onClick={() => executeCommandById(COMMAND_IDS.toggleFocusMode)}
              >
                <Icon name={focus_mode ? "collapse" : "expand"} />
                {focus_mode && <span>{t(focus_title)}</span>}
              </button>
            </div>}
            <div className="status-terminal-controls" hidden={!show_terminal}>
              <div ref={setPaneControlsHost} />
                <TerminalControls
                  on_resume={focus_visible_pane}
                  grid_fit={grid_fit}
                  state={resize_display_state}
                  live_grid_size={live_grid_size}
                  resize_control_status={resize_control_status}
                  onRequestResizeControl={(acquire) => executeCommandById(COMMAND_IDS.toggleResizeControl, {
                    session_key: activeTabKey ?? undefined, acquire_resize_control: acquire,
                  })}
                  viewport_mode={viewport_mode}
                  onSelectViewportMode={selectViewportMode}
                />
            </div>
            <NotificationBell store={notifications} />
          </StatusBar>
        </div>
        <Notifications store={notifications} blocked={dialogOpen || quick_navigation_open || workspace.closing} />
        {archives_open && <ArchiveBrowser targets={sidebarTargets} on_close={() => {
          setArchivesOpen(false);
          restoreQuickNavigationOrigin();
        }} />}
        {taskWorkspace.editorId ? (
          <TaskEditor
            key={taskWorkspace.editorKey}
            model={taskWorkspace}
            saved={taskWorkspace.saved}
          />
        ) : null}
        {portSelection ? (
          <PortPanel
            model={portControls}
            initial={portSelection}
            onConnect={(target, selection, update) => {
              setReturnToPorts({ selection, update });
              setPortSelection(null);
              connectHostMethod(target);
            }}
            onClose={() => {
              setPortSelection(null);
              restoreQuickNavigationOrigin();
            }}
          />
        ) : keybindingsOpen ? (
          <KeybindingsFlow
            commands={commands}
            document={keybindings.document}
            path={keybindings.path}
            error={keybindings.error}
            platform={shortcutPlatform}
            onSave={keybindings.save}
            onClose={() => {
              setKeybindingsOpen(false);
              deferTerminalFocus();
            }}
          />
        ) : new_shell ? (
          <NewShellFlow
            initial_target={new_shell.target}
            initial_directory={new_shell.directory}
            folders={folder_sources}
            targets={connectionTargets}
            hosts={workspace.hosts}
            gateways={workspace.ssh_gateways}
            discoveryMessage={discoveryWarning ?? (workspace.discoveryLoading ? t("shell.discovering_tailscale") : null)}
            onVerifyHost={recoverHost}
            onConnectionChange={hostConnections.connectionChanged}
            onCreate={(target, directory, shell) => {
              // Back can switch hosts. Keep the source position only for its original environment.
              const same_host = new_shell.target && directoryDraftKey(target) === directoryDraftKey(new_shell.target);
              const folder = directory ? shellFolders(target, folder_sources).find((entry) => entry.cwd === directory) : null;
              return create(target, {
                cwd: directory, display: folder?.display, shell,
                after_tab_key: same_host ? new_shell.after_tab_key : undefined,
              });
            }}
            onClose={(outcome) => {
              setNewShell(null);
              if (outcome === "cancelled") {
                restoreQuickNavigationOrigin();
                return;
              }
              quick_navigation_origin.current = null;
              deferTerminalFocus();
            }}
          />
        ) : session_import ? (
          <AddExistingSessionFlow
            initial_target={session_import.target}
            targets={connectionTargets}
            hosts={workspace.hosts}
            gateways={workspace.ssh_gateways}
            discoveryMessage={discoveryWarning ?? (workspace.discoveryLoading ? t("shell.discovering_tailscale") : null)}
            known={sessions}
            onVerifyHost={recoverHost}
            onConnectionChange={hostConnections.connectionChanged}
            onAdd={(entries) => {
              if (!canChangeWorkspaceTabs()) return false;
              refreshGuardRef.current.recordMutation();
              const save = workspace.importSessions(entries);
              sessionsRef.current = workspace.viewRef.current.sessions;
              return save;
            }}
            onRetrySave={() => persistWorkspace(true)}
            onClose={() => {
              setSessionImport(null);
              restoreQuickNavigationOrigin();
            }}
          />
        ) : pending_rename ? (
          <RenameSessionDialog
            key={sessionKey(pending_rename)}
            session={pending_rename}
            folder={actionFolder(pending_rename)}
            on_rename={(name) => submitSessionRename(pending_rename, name)}
            on_close={() => {
              setPendingRename(null);
              restoreQuickNavigationOrigin();
            }}
          />
        ) : confirmation ? (
          <SessionActionDialog
            action={confirmation.action}
            session={confirmation_session}
            folder={confirmation_session && actionFolder(confirmation_session)}
            host_paused={confirmation_session && hostConnections.isPaused(confirmation_session.target)}
            layout={session_layouts.layouts.get(confirmation.session_key)}
            tab_open={open_tab_keys.has(confirmation.session_key)}
            shortcut={closeShortcutLabel}
            on_cancel={cancelSessionAction}
            on_confirm={(session) => confirmSessionAction(confirmation.action, session)}
          />
        ) : connectPicker ? (
          <HostPicker
            title={t("shell.connect_host")}
            description={[t("shell.choose_host"), discoveryWarning || (workspace.discoveryLoading ? t("shell.discovering_tailscale") : "")].filter(Boolean).join("\n")}
            targets={connectableTargets}
            hosts={workspace.hosts}
            previous={connectPicker.previous}
            onCancel={() => {
              setConnectPicker(null);
              restoreQuickNavigationOrigin();
            }}
            onSelect={(choice) => {
              const target = connectableTargets.find((candidate) => targetKey(candidate) === choice.target_key);
              if (!target) return;
              setConnectPicker(null);
              setHostFlow({ target, picker_choice: choice });
            }}
          />
        ) : addHostOpen ? (
          <SshHostFlow
            suggestions={hostSuggestions}
            tailscaleDevices={tailscaleDevices}
            discoveryLoading={workspace.discoveryLoading}
            discoveryFailed={workspace.tailscaleState === "error"}
            warning={discoveryWarning}
            gateways={workspace.ssh_gateways}
            hosts={workspace.hosts}
            vpn_connections={vpn.connections}
            vpn_statuses={vpn.statuses}
            vpn_observation={vpn}
            vpn_loading={!vpn.catalog_loaded && vpn.catalog_loading}
            vpn_error={vpn.catalog_error ?? vpn.status_error}
            onSaveNewHost={saveNewHost}
            onClose={() => {
              setAddHostOpen(false);
              restoreQuickNavigationOrigin();
            }}
          />
        ) : methodDraft && methodNameOpen ? (
          <QuickInput
            key="method-name"
            title={t("shell.connection_method", { v1: methodDraft.host_name })}
            description={t("shell.method_name_help")}
            mode={{ kind: "input", label: t("shell.method_name"), initial_value: methodDraft.method_name }}
            onCancel={() => { setMethodDraft(null); setMethodNameOpen(false); }}
            onSubmit={(value) => {
              const name = value.trim();
              if (!name || name.length > 4096 || /[\x00-\x1f\x7f]/u.test(name)) return;
              setMethodDraft({ ...methodDraft, method_name: name });
              setMethodNameOpen(false);
            }}
          />
        ) : methodDraft ? (
          <SshHostFlow
            suggestions={hostSuggestions}
            tailscaleDevices={tailscaleDevices}
            warning={discoveryWarning}
            gateways={workspace.ssh_gateways}
            hosts={workspace.hosts}
            editing_host_id={methodDraft.host_id}
            vpn_connections={vpn.connections}
            vpn_statuses={vpn.statuses}
            vpn_observation={vpn}
            vpn_loading={!vpn.catalog_loaded && vpn.catalog_loading}
            vpn_error={vpn.catalog_error ?? vpn.status_error}
            initialTarget={methodDraft.initial_target}
            default_target={methodDraft.default_target}
            expectedIdentity={methodHost ? expectedHostIdentity(methodHost) : undefined}
            onSaveConnection={saveConnection}
            onConnectionChange={(target, state, message) => {
              if (target.kind === "ssh" && methodDraft.host_id) {
                hostConnections.connectionChanged({ ...target, host_id: methodDraft.host_id }, state, message);
              }
            }}
            onClose={() => { setMethodDraft(null); setMethodNameOpen(false); }}
          />
        ) : settingsHost ? (
          <HostSettingsDialog
            key={settingsHost.host_id}
            host={settingsHost}
            vpn_connections={vpn.connections}
            onSave={saveHostSettings}
            onAddMethod={() => editMethod(settingsHost)}
            onEditMethod={(method) => editMethod(settingsHost, method)}
            onConnect={(method) => connectHostMethod(hostTarget(settingsHost, workspace.ssh_gateways, method.method_id, workspace.hosts), method.method_id)}
            on_update_components={settingsTarget?.kind === "ssh" && !settingsTarget.unavailable && supportsComponentUpdate(settingsTarget) ? () => {
              setHostSettingsId(null);
              setComponentUpdateContext({ targets: [settingsTarget] });
            } : undefined}
            on_remove={settingsHost.source !== "ssh_config" && settingsHost.source !== "tailscale" ? async () => {
              await removeHost(hostTarget(settingsHost, workspace.ssh_gateways, undefined, workspace.hosts));
            } : undefined}
            onClose={() => {
              setHostSettingsId(null);
              restoreQuickNavigationOrigin();
            }}
          />
        ) : hostFlow !== null ? (
          <ConnectHostFlow
            key={hostFlow.manual_reconnect_id ?? "connect-host"}
            suggestions={hostSuggestions}
            warning={discoveryWarning}
            target={hostFlow.target}
            host={hostFlow.manual_reconnect_id === undefined
              ? workspace.hosts.find((host) => host.host_id === hostFlow.target.host_id)
              : undefined}
            selected_method_id={hostFlow.selected_method_id}
            method_query={hostFlow.picker_choice?.method_query}
            gateways={workspace.ssh_gateways}
            hosts={workspace.hosts}
            updateRequired={returnToPorts?.update === true || hostFlow.update_required === true}
            onVerified={async (target, remote_info) => {
              const id = hostFlow.manual_reconnect_id;
              const isCurrent = () => id === undefined ||
                (manualReconnectFlow.current?.id === id && !manualReconnectFlow.current.signal.aborted);
              if (!isCurrent()) throw { code: "attachment_cancelled", message: t("shell.reconnect_cancelled") };
              if (id !== undefined && !sameSshEndpoint(target, hostFlow.target)) {
                throw new LocalizedError("shell.reconnect_route_changed");
              }
              const recovered = await recoverHost(target, remote_info);
              if (!isCurrent()) throw { code: "attachment_cancelled", message: t("shell.reconnect_cancelled") };
              return recovered;
            }}
            onConnectionChange={hostConnections.connectionChanged}
            onConnected={(target) => {
              if (hostFlow.manual_reconnect_id !== undefined) {
                const pending = manualReconnectFlow.current;
                if (pending?.id === hostFlow.manual_reconnect_id) {
                  pending.finish(sameSshEndpoint(target, hostFlow.target));
                }
                return;
              }
              void resumeHost(target, hostFlow.resume_session_key).catch((failure) =>
                notifyFailure(message("shell.resume_failed"), message("command.category_hosts"), failure),
              );
            }}
            onClose={(outcome) => {
              if (hostFlow.manual_reconnect_id !== undefined) {
                const pending = manualReconnectFlow.current;
                if (pending?.id === hostFlow.manual_reconnect_id) pending.finish(false);
                return;
              }
              if (hostFlowRef.current !== hostFlow) return;
              setHostFlow(null);
              if (returnToPorts) {
                setPortSelection(returnToPorts.selection);
                setReturnToPorts(null);
                return;
              }
              if (hostFlow.picker_choice && outcome !== "connected") {
                setConnectPicker({ previous: hostFlow.picker_choice });
                return;
              }
              if (outcome !== "connected") {
                restoreQuickNavigationOrigin();
              } else {
                quick_navigation_origin.current = null;
                resumeActivePane();
              }
            }}
          />
        ) : daemonRestartConfirmationPending ? (
          <QuickInput
            title={t("command.restart_daemon")}
            description={t("shell.restart_confirm")}
            mode={{
              kind: "confirm",
              confirm_label: t("command.restart_daemon"),
              destructive: true,
            }}
            onCancel={cancelDaemonRestart}
            onSubmit={confirmDaemonRestart}
          />
        ) : component_update_context ? (
          <UpdateComponentsDialog targets={connectionTargets} context={component_update_context} on_updated={() => { void hostConnections.refresh(); void vpn.refresh(); }} on_close={() => setComponentUpdateContext(null)} />
        ) : recent_tabs_open ? (
          <RecentTabSwitcher
            pinned_tab_keys={pinned_tab_keys}
            unseen_output_keys={unseen_output_keys}
            tabs={buildRecentTabs({
              tabs, task_tabs: workspace.task_tabs, tasks: taskWorkspace.tasks, hosts: workspace.hosts,
              shell_states: displayedTabShellStates, attachment_states, tab_order: workspace.tab_order,
              recent_keys: recent_tab_keys, host_colors: workspace.host_colors, locale,
            }).filter((tab) => !pending_tab_keys.has(tab.tab_key))}
            active_key={activeTabKey}
            on_select={selectRecentTab}
            on_dismiss={dismissRecentTabs}
          />
        ) : paletteOpen ? (
          <CommandPalette
            commands={commands}
            platform={shortcutPlatform}
            onDismiss={dismissPalette}
            onExecute={executeCommand}
          />
        ) : null}
      </CommandProvider>
  );
}
