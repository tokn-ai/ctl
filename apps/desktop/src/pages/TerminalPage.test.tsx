// @vitest-environment jsdom
import { flushSync } from "react-dom";
import userEvent from "@testing-library/user-event";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { StrictMode } from "react";
import type { ComponentProps } from "react";
import type {
  AttachmentViewState,
  ConnectionTarget,
  SessionListResponse,
  SessionSummary,
  WorkspaceDocument,
  WorkspaceSnapshot,
  HostCatalogDocument,
  HostCatalogSnapshot,
  KeybindingsDocument,
  ManagedTask,
  TaskDefinition,
  TaskDefinitionScope,
  SavedTaskDefinition,
  WorkspacePortForward,
  SshPrompt,
  TailscaleDeviceCatalog,
} from "../lib/types";
import { projectedHostId, tailscaleHostId, restoreWorkspace } from "../features/workspace/workspaceModel";
import { TerminalPage } from "./TerminalPage";
import { NUMBERED_TAB_COMMAND_IDS } from "../features/commands/commandIds";
import { detectShortcutPlatform, formatKeybinding } from "../features/commands/keybindings";
import { COMMAND_IDS } from "../features/commands/terminalCommands";
import { NATIVE_COMMAND_EVENT } from "../features/commands/useNativeCommandEvents";
import { COMPONENT_RESET_EVENT } from "../features/about/useComponentActionEvents";
import { useAttachmentNotifications } from "../features/notifications/useAttachmentNotifications";
import { useManualReconnect } from "../features/attachment/ManualReconnect";
import { initialAttachmentState } from "../features/attachment/attachmentState";
import * as paneAttachments from "../features/attachment/useAttachment";
import type { XtermRenderer } from "../features/terminal/XtermRenderer";
import { LOCAL_TARGET, LOCAL_WSL_TARGET, sessionKey } from "../features/targets/targets";
import { publishSessionView, registerAttachmentControl, requestSessionResizeControl } from "../features/attachment/componentActions";

const nativeEvents = vi.hoisted(() => ({
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
}));
const nativeWindow = vi.hoisted(() => ({
  onCloseRequested: vi.fn(),
  listen: vi.fn(),
}));
const terminalSurface = vi.hoisted(() => ({
  on_input: null as ((data: Uint8Array) => void) | null,
  on_ready: null as ((renderer: XtermRenderer | null) => void) | null,
}));
const manualReconnect = vi.hoisted(() => ({
  request: null as ReturnType<typeof useManualReconnect>,
}));
const remoteInfo = { remote_id: "ad6a8b53-bae0-45ce-8f09-5cb084a6c843", agent_version: "0.1.0" };

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(
    async (name: string, callback: (event: { payload: unknown }) => void) => {
      nativeEvents.listeners.set(name, callback);
      return () => {
        if (nativeEvents.listeners.get(name) === callback) nativeEvents.listeners.delete(name);
      };
    },
  ),
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => nativeWindow,
}));

const api = vi.hoisted(() => ({
  closeAttachmentWindow: vi.fn(),
  listSavedCredentials: vi.fn(),
  listIdentityFiles: vi.fn(),
  importCredentialMetadata: vi.fn(),
  saveIdentityPassphrase: vi.fn(),
  forgetIdentityPassphrase: vi.fn(),
  forgetSavedCredential: vi.fn(),
  getComponentVersions: vi.fn(),
  checkComponentUpdates: vi.fn(),
  updateComponents: vi.fn(),
  preflightComponentAction: vi.fn(),
  executeComponentAction: vi.fn(),
  acknowledgeComponentReconnect: vi.fn(),
  taskRequest: vi.fn(),
  loadTaskDefinitions: vi.fn(),
  saveTaskDefinition: vi.fn(),
  removeTaskDefinition: vi.fn(),
  restartTaskDaemon: vi.fn(),
  loadWorkspace: vi.fn(),
  updateWorkspace: vi.fn(),
  loadHosts: vi.fn(),
  updateHosts: vi.fn(),
  listSessions: vi.fn(),
  inspectKnownSessions: vi.fn(),
  listSshConfigHosts: vi.fn(),
  listTailscaleDevices: vi.fn(),
  listSshIdentityFiles: vi.fn(),
  setNativeWindowTitle: vi.fn(),
  createSession: vi.fn(),
  renameSession: vi.fn(),
  killSession: vi.fn(),
  sessionArchive: vi.fn(),
  sessionCache: vi.fn(),
  restartLocalDaemon: vi.fn(),
  forgetSshCredentials: vi.fn(),
  probeSshHost: vi.fn(),
  sshConnectionStatus: vi.fn(),
  sshReachability: vi.fn(),
  disconnectSshHost: vi.fn(),
  cancelSshProbe: vi.fn(),
  respondSshPrompt: vi.fn(),
  configurePortForward: vi.fn(),
  listPortForwards: vi.fn(),
  loadVpnConnections: vi.fn(),
  saveVpnConnection: vi.fn(),
  deleteVpnConnection: vi.fn(),
  connectVpn: vi.fn(),
  vpnStatus: vi.fn(),
  stopVpn: vi.fn(),
  listRemoteListeners: vi.fn(),
  checkLocalPort: vi.fn(),
  loadKeybindings: vi.fn(),
  saveKeybindings: vi.fn(),
  syncCommandMenu: vi.fn(),
}));
const attachment = vi.hoisted(() => ({
  on_live_output: undefined as ((session_key: string) => void) | undefined,
  states: [] as AttachmentViewState[],
  session_state: undefined as AttachmentViewState | undefined,
  session_keys: new Set<string>(),
  selectExisting: vi.fn(),
  state: {
    phase: "idle",
    error_code: null,
    attachment_id: null,
    session: null,
    input_lease: { held: false, owned_by_client: false },
    layout_lease: { held: false, owned_by_client: false },
    shell_state: null,
    has_applied_content: false,
    reconnect_sequence: null,
    history_loading: false,
    history_gap: false,
    terminal_size_mismatch: false,
    resize_with_window: false,
    resize_control_desired: false,
    message: null,
  },
  connect: vi.fn(),
  restoreBackground: vi.fn(),
  reconnect: vi.fn(),
  detach: vi.fn(),
  closeSession: vi.fn(),
  handleInput: vi.fn(),
  toggleInputLease: vi.fn(),
  toggleResizeWithWindow: vi.fn(),
  requestResizeControl: vi.fn(),
  cancelPendingConnection: vi.fn(),
  resetAfterDaemonRestart: vi.fn(),
  forgetRestartedSessions: vi.fn(),
}));
vi.mock("../lib/tauri", async (original) => ({
  ...(await original<object>()),
  ...api,
}));
vi.mock("../features/attachment/useSessionAttachments", () => ({
  useSessionAttachments: (_renderer: unknown, on_live_output?: (session_key: string) => void) => {
    attachment.on_live_output = on_live_output;
    manualReconnect.request = useManualReconnect();
    useAttachmentNotifications(attachment as unknown as Parameters<typeof useAttachmentNotifications>[0]);
    return {
      ...attachment,
      storage_error: null,
      controllers: null,
      session_state: attachment.session_state ?? attachment.state,
      states: attachment.states,
      selected_session_key: attachment.state.session ? sessionKey(attachment.state.session) : null,
      retainSessions: vi.fn(),
      disconnectHost: async (host_id: string) => {
        const session = attachment.state.session as SessionSummary | null;
        if (session?.target.kind === "ssh" && session.target.host_id === host_id) await attachment.detach();
      },
    };
  },
}));
vi.mock("../components/terminal/TerminalSurface", async () => {
  const { SessionConnectionBanner } = await import("../components/terminal/SessionBanner");
  return { TerminalSurface: ({
    ended_message, onInput, onReady, fitted_size, phase, hasSession, connection_state, reconnect_error,
    on_reconnect, reconnect_available = true, interaction_enabled = true, retry_paused = false,
  }: ComponentProps<typeof import("../components/terminal/TerminalSurface").TerminalSurface>) => {
    terminalSurface.on_input = onInput;
    terminalSurface.on_ready = onReady;
    return <div className="terminal-container" data-fitted-size={fitted_size}>Terminal renderer
      {hasSession && !ended_message && ["error", "disconnected", "retry_wait", "reconnecting"].includes(phase) ? <SessionConnectionBanner
        state={{ session: connection_state?.session ?? null, error_code: connection_state?.error_code ?? null, phase, message: reconnect_error ?? null }}
        on_reconnect={() => { void on_reconnect?.(); }} reconnect_available={reconnect_available} interaction_enabled={interaction_enabled} retry_paused={retry_paused} /> : null}
    </div>;
  } };
});

function snapshot(): WorkspaceSnapshot {
  return {
    revision: "one",
    document: {
      schema_version: 9,
      workspace_id: "default",
      sessions: [
        {
          host_id: "test-id",
          session_id: "known-id",
          name: "remembered",
          last_known_cwd: "/work",
          last_known_cwd_display: "~/work",
        },
      ],
      tabs: [{ host_id: "test-id", session_id: "known-id" }],
      active_tab: { host_id: "test-id", session_id: "known-id" },
    },
  };
}

function hostSnapshot(): HostCatalogSnapshot {
  return {
    revision: "hosts-one",
    document: {
      schema_version: 1,
      hosts: ["test", "unused"].map((destination) => ({
        host_id: `${destination}-id`,
        name: destination,
        preferred_method_id: "default",
        connection_methods: [{ method_id: "default", name: "SSH", target: { kind: "ssh", destination } }],
      })),
      ssh_gateways: [],
    },
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  api.createSession.mockReset();
  api.getComponentVersions.mockResolvedValue({ components: [] });
  api.checkComponentUpdates.mockResolvedValue({ default_channel: "nightly", local_development: false, catalog: null, error: null });
  attachment.state.phase = "idle";
  attachment.state.error_code = null;
  attachment.state.message = null;
  attachment.state.session = null;
  attachment.state.shell_state = null;
  attachment.state.layout_lease = { held: false, owned_by_client: false };
  attachment.state.resize_with_window = false;
  attachment.state.resize_control_desired = false;
  attachment.requestResizeControl.mockReset().mockResolvedValue(undefined);
  attachment.states = [];
  attachment.session_state = undefined;
  attachment.on_live_output = undefined;
  attachment.session_keys.clear();
  attachment.selectExisting.mockReset().mockImplementation((key: string) => attachment.session_keys.has(key));
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  nativeWindow.onCloseRequested.mockResolvedValue(() => {});
  nativeWindow.listen.mockResolvedValue(() => {});
  api.closeAttachmentWindow.mockResolvedValue(undefined);
  api.restartTaskDaemon.mockResolvedValue(undefined);
  api.taskRequest.mockResolvedValue({ type: "task_list", tasks: [] });
  api.loadTaskDefinitions.mockImplementation(async (scope: TaskDefinitionScope) => ({ scope, path: "/test/definitions.json", definitions: [] }));
  api.saveTaskDefinition.mockImplementation(async (_scope: TaskDefinitionScope, definition_id: string, _expected_revision: string | null, definition: TaskDefinition) => ({ definition_id, revision: "saved-revision", definition }));
  api.removeTaskDefinition.mockResolvedValue(undefined);
  nativeEvents.listeners.clear();
  window.localStorage.clear();
  api.loadWorkspace.mockResolvedValue(snapshot());
  api.loadHosts.mockResolvedValue(hostSnapshot());
  api.loadKeybindings.mockResolvedValue({
    path: "/test/keybindings.json",
    revision: null,
    document: { schema_version: 1, overrides: [] },
  });
  api.syncCommandMenu.mockResolvedValue({ rejected: [] });
  api.saveKeybindings.mockImplementation(
    async (_revision: string | null, document: KeybindingsDocument) => ({
      path: "/test/keybindings.json",
      revision: JSON.stringify(document),
      document,
    }),
  );
  api.updateWorkspace.mockImplementation(
    async (_revision: string | null, document: WorkspaceDocument) => ({
      revision: crypto.randomUUID(),
      document,
    }),
  );
  api.updateHosts.mockImplementation(
    async (_revision: string | null, document: HostCatalogDocument) => ({
      revision: crypto.randomUUID(),
      document,
    }),
  );
  api.listSshConfigHosts.mockResolvedValue({
    hosts: [{ destination: "only-in-ssh-config" }],
    warnings: [],
  });
  api.listTailscaleDevices.mockResolvedValue({ devices: [], warnings: [], state: "not_installed" });
  api.listSshIdentityFiles.mockResolvedValue({ identity_files: [], warnings: [] });
  api.setNativeWindowTitle.mockResolvedValue(undefined);
  api.forgetSshCredentials.mockResolvedValue(undefined);
  api.listIdentityFiles.mockResolvedValue({ metadata_import_required: false, keychain_message: null, identity_files: [], complete: true, warning: null, keychain_available: true, checked_at_ms: 3000 });
  api.listSavedCredentials.mockResolvedValue({ metadata_import_required: false, credentials: [], sources: [
    { source: "keychain", state: "ready", message: null },
    { source: "vpn", state: "ready", message: null },
  ], checked_at_ms: 1 });
  api.forgetSavedCredential.mockResolvedValue(undefined);
  api.sessionArchive.mockResolvedValue({ kind: "saved" });
  api.sessionCache.mockResolvedValue({ kind: "archived" });
  api.probeSshHost.mockReset().mockResolvedValue(remoteInfo);
  api.sshConnectionStatus.mockReset().mockResolvedValue({ connected: true, manually_disconnected: false });
  api.sshReachability.mockReset().mockResolvedValue({ state: "unavailable", reason: "connection_refused", message: null });
  api.disconnectSshHost.mockReset().mockResolvedValue(undefined);
  api.cancelSshProbe.mockResolvedValue(undefined);
  api.respondSshPrompt.mockReset().mockResolvedValue(undefined);
  api.listPortForwards.mockResolvedValue([]);
  api.loadVpnConnections.mockResolvedValue({ revision: null, connections: [] });
  api.vpnStatus.mockResolvedValue({ connections: [], supports_multiple: true });
  api.listRemoteListeners.mockResolvedValue({ listeners: [], warnings: [] });
  api.checkLocalPort.mockImplementation(async (port: number) => ({ port, available: true, message: null }));
  api.configurePortForward.mockImplementation(async (_target: ConnectionTarget, forward: WorkspacePortForward, enabled: boolean) => ({
    forward, state: enabled ? "active" : "waiting_for_authentication", message: null,
  }));
  api.inspectKnownSessions.mockResolvedValue([]);
  api.killSession.mockResolvedValue(undefined);
  attachment.connect.mockResolvedValue(undefined);
  attachment.detach.mockResolvedValue(undefined);
});
afterEach(() => {
  cleanup();
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  vi.restoreAllMocks();
});

function newSession(
  target: ConnectionTarget = { kind: "local" },
): SessionSummary {
  return {
    target,
    session_id: "created-id",
    name: "created-shell",
    status: "running",
    next_sequence: "0",
    terminal_size: {
      columns: 80,
      rows: 24,
      pixel_width: null,
      pixel_height: null,
    },
  };
}

function discoveredSessions(target: ConnectionTarget): SessionListResponse {
  const session = newSession(target);
  const shell = {
    shell_type: "zsh", prompt_phase: "at_prompt", running_command: null, tui_hint: "inline",
    revision: "1", observed_sequence: "1",
  } as const;
  return {
    // The second ID is already remembered on another host.
    sessions: [session, { ...session, session_id: "known-id", name: "test-runner" }],
    shell_states: {
      "created-id": { ...shell, cwd: "/work/app", cwd_display: "~/app" },
      "known-id": { ...shell, cwd: "/work/tests", cwd_display: "~/tests" },
    },
  };
}

function shortcut(code: string, shiftKey = true) {
  const macos = detectShortcutPlatform() === "macos";
  fireEvent.keyDown(window, {
    code,
    ctrlKey: !macos,
    metaKey: macos,
    shiftKey,
  });
}

function nativeCommand(commandId: string, count = 1) {
  const listener = nativeEvents.listeners.get(NATIVE_COMMAND_EVENT);
  expect(listener).toBeDefined();
  act(() => {
    for (let index = 0; index < count; index += 1) {
      listener!({ payload: commandId });
    }
  });
}

function localSidebarNames() {
  const group = screen.getByRole("region", { name: "local sessions" });
  return Array.from(group.querySelectorAll(".session-row .session-title strong"), (title) => title.textContent);
}

function newTabWorkspace(target: typeof LOCAL_TARGET | typeof LOCAL_WSL_TARGET = LOCAL_TARGET) {
  const source = { ...newSession(target), session_id: "source", name: "source" };
  const host_id = target.kind === "local" ? "local" : target.host_id;
  const saved: WorkspaceSnapshot = {
    revision: "ordered-tabs",
    document: {
      schema_version: 9,
      workspace_id: "default",
      sessions: ["first", "source", "last"].map((id) => ({
        host_id: id === "source" ? host_id : "local", session_id: id, name: id,
        last_known_cwd: `/${id}`, last_known_cwd_display: `/${id}`,
      })),
      task_references: [{ host_id: "local", task_id: "job", definition_id: null, applied_revision: null, is_default: false }],
      tabs: [
        { kind: "session", host_id: "local", session_id: "first" },
        { kind: "session", host_id, session_id: "source" },
        { kind: "task", host_id: "local", task_id: "job" },
        { kind: "session", host_id: "local", session_id: "last" },
      ],
      active_tab: { kind: "session", host_id, session_id: "source" },
    },
  };
  api.loadWorkspace.mockResolvedValue(saved);
  attachment.session_keys.add(sessionKey(source));
  Object.assign(attachment.state, {
    phase: "attached", session: source,
    shell_state: {
      shell_type: "unknown", cwd: "/source", cwd_display: "~/source", running_command: null,
      prompt_phase: "at_prompt", tui_hint: "unknown", revision: "1", observed_sequence: "0",
    },
  });
  return { source, saved };
}

function showSplitGrid(session: SessionSummary & { view_id: string }, columns: number, revision: string) {
  const ids = ["left", "right"];
  const terminal_size = { ...session.terminal_size, columns: columns / 2 };
  act(() => publishSessionView({
    session: { ...session, terminal_id: "right" }, attachment_id: "sibling",
    view: {
      session_id: session.session_id, session_name: session.name, view_id: session.view_id, revision,
      canvas_size: { ...session.terminal_size, columns }, zoomed_terminal_id: null,
      panes: ids.map((terminal_id, index) => ({
        terminal_id, left: terminal_size.columns * index, top: 0, columns: terminal_size.columns, rows: terminal_size.rows,
      })),
      terminals: ids.map((terminal_id) => ({ terminal_id, name: terminal_id, next_sequence: "0", terminal_size })),
      layout: { kind: "split", axis: "horizontal", children: ids.map((terminal_id) => ({ kind: "terminal", terminal_id })) },
    },
  }));
}

function sshTabsWithTask() {
  const saved = snapshot();
  const task = { kind: "task", host_id: "local", task_id: "job" } as const;
  saved.document.task_references = [{ host_id: task.host_id, task_id: task.task_id, definition_id: null, applied_revision: null, is_default: false }];
  saved.document.sessions.push({
    host_id: "unused-id", session_id: "live", name: "background", last_known_cwd: null, last_known_cwd_display: null,
  });
  saved.document.pinned_tabs = [saved.document.tabs[0]];
  saved.document.tabs.unshift(task);
  saved.document.tabs.push({ kind: "session", host_id: "unused-id", session_id: "live" });
  saved.document.active_tab = task;
  api.loadWorkspace.mockResolvedValue(saved);
  const [remembered, background] = restoreWorkspace(saved.document, hostSnapshot().document).tabs;
  const background_key = sessionKey(background);
  attachment.session_keys.add(background_key);
  attachment.states = [{
    ...attachment.state, phase: "attached", attachment_id: "background-attachment", session: background,
  } as AttachmentViewState];
  return { remembered, background_key, saved };
}

function expectNoSshActivation() {
  expect(attachment.connect).not.toHaveBeenCalled();
  expect(attachment.reconnect).not.toHaveBeenCalled();
  expect(api.probeSshHost).not.toHaveBeenCalled();
  expect(api.respondSshPrompt).not.toHaveBeenCalled();
  expect(api.inspectKnownSessions).not.toHaveBeenCalled();
  expect(screen.queryByRole("dialog")).toBeNull();
}

function interactiveTaskWorkspace() {
  const { source, saved } = newTabWorkspace();
  const task_session = { ...newSession(), session_id: "task-shell" };
  const task: ManagedTask = {
    task_id: "job",
    definition: { name: "Build", program: "cargo", arguments: ["build"], working_directory: null, execution_mode: "interactive" },
    desired_state: "running",
    active_run: {
      run_id: "build-run", state: "running", started_at_ms: 1, ended_at_ms: null, exit_code: null,
      interactive: { session_id: task_session.session_id, instance_id: "task-instance", ctmux_socket: "task.sock", released: false },
    },
    last_run: null,
  };
  api.taskRequest.mockResolvedValue({ type: "task_list", tasks: [task] });
  return { source, task_session, task, saved };
}

function sidebarAction(name: string): HTMLElement {
  if (["Credentials", "About ctmux", "Configure Keyboard Shortcuts"].includes(name)) {
    flushSync(() => fireEvent.click(screen.getByRole("button", { name: "Settings" })));
    return screen.getByRole("button", { name });
  }
  const sidebar = within(screen.getByRole("complementary", { name: "ctmux sessions" }));
  if (name === "New shell") return sidebar.getByRole("button", { name });
  const menu = "Add or manage sessions";
  flushSync(() => fireEvent.click(sidebar.getByRole("button", { name: menu })));
  return within(screen.getByRole("menu", { name: menu })).getByRole("menuitem", { name });
}

async function findSidebarAction(name: string): Promise<HTMLElement> {
  await waitFor(() => expect(document.querySelector("main")?.hasAttribute("inert")).toBe(false));
  return sidebarAction(name);
}

async function findPaneExitClose(reason: string) {
  const footer = within(await screen.findByLabelText("Workspace status"));
  const close = await footer.findByRole("button", { name: "Close" });
  const controls = within(close.closest<HTMLElement>(".view-controls")!);
  expect(controls.getByRole("status").textContent).toBe(reason);
  return close;
}

async function openHostActions(host: string) {
  const name = `Host actions for ${host}`;
  fireEvent.click(await screen.findByRole("button", { name }));
  return screen.getByRole("menu", { name });
}

async function chooseHostAction(host: string, action: string) {
  const menu = await openHostActions(host);
  fireEvent.click(await within(menu).findByRole("menuitem", { name: action }));
  expect(menu.isConnected).toBe(false);
}

function chooseSessionAction(session: string, action: string) {
  const name = `Session actions for ${session}`;
  fireEvent.click(screen.getByRole("button", { name }));
  const menu = screen.getByRole("menu", { name });
  fireEvent.click(within(menu).getByRole("menuitem", { name: action }));
  expect(menu.isConnected).toBe(false);
}

describe("workspace-backed terminal page", () => {
  it("opens the exact remembered session from the empty workspace only after it is selected", async () => {
    const saved = snapshot();
    saved.document.tabs = [];
    saved.document.active_tab = null;
    saved.document.sessions.unshift({
      host_id: "local", session_id: "other-id", name: "remembered", last_known_cwd: null, last_known_cwd_display: null,
    });
    api.loadWorkspace.mockResolvedValue(saved);
    render(<TerminalPage />);
    const start = await screen.findByRole("region", { name: "Open a terminal" });
    const remembered = within(start).getByRole("list", { name: "Remembered sessions" });
    const remote = within(remembered).getByRole<HTMLButtonElement>("button", { name: /remembered.*test/i });
    await waitFor(() => expect(remote.disabled).toBe(false));
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(api.listSessions).not.toHaveBeenCalled();
    expect(api.probeSshHost).not.toHaveBeenCalled();

    fireEvent.click(remote);
    await waitFor(() => expect(attachment.connect).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      target: expect.objectContaining({ kind: "ssh", host_id: "test-id" }), session_id: "known-id",
    }), { resize_with_window: false, exact_session_id: true }));
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    expect(screen.queryByRole("region", { name: "Open a terminal" })).toBeNull();
    expect(api.listSessions).not.toHaveBeenCalled();
  });

  it("persists a chosen host dot color, shares it with tabs, and restores the default", async () => {
    render(<TerminalPage />);
    const picker = await screen.findByRole("button", { name: "Change color for test" });
    await waitFor(() => expect((picker as HTMLButtonElement).disabled).toBe(false));
    const tab = screen.getByRole("tab").closest<HTMLElement>(".terminal-tab")!;
    const original_color = tab.style.getPropertyValue("--host-color");
    const connection_count = attachment.connect.mock.calls.length;
    fireEvent.click(picker);
    fireEvent.click(screen.getByRole("button", { name: "Blue" }));
    await waitFor(() => expect(tab.style.getPropertyValue("--host-color")).toBe("#91b7f2"));
    const saved = api.updateHosts.mock.lastCall![1] as HostCatalogDocument;
    expect(saved.schema_version).toBe(2);
    expect(saved.host_colors).toEqual({ "test-id": "#91b7f2" });
    expect(saved.hosts).toEqual(hostSnapshot().document.hosts);
    expect(picker.querySelector<HTMLElement>(".host-color-dot")?.style.color).toBe("rgb(145, 183, 242)");
    expect(attachment.connect).toHaveBeenCalledTimes(connection_count);
    cleanup();
    api.loadHosts.mockResolvedValue({ revision: "saved-colors", document: saved });
    render(<TerminalPage />);
    const restored_picker = await screen.findByRole("button", { name: "Change color for test" });
    await waitFor(() => expect((restored_picker as HTMLButtonElement).disabled).toBe(false));
    const restored_tab = screen.getByRole("tab").closest<HTMLElement>(".terminal-tab")!;
    expect(restored_tab.style.getPropertyValue("--host-color")).toBe("#91b7f2");
    fireEvent.click(restored_picker);
    fireEvent.click(screen.getByRole("button", { name: "Reset" }));
    await waitFor(() => expect(restored_tab.style.getPropertyValue("--host-color")).toBe(original_color));
    expect(api.updateHosts.mock.lastCall![1]).not.toHaveProperty("host_colors");
  });

  it("keeps the current host color when saving the preference fails", async () => {
    api.updateHosts.mockRejectedValueOnce(new Error("Could not save host color"));
    render(<TerminalPage />);
    const picker = await screen.findByRole("button", { name: "Change color for test" });
    await waitFor(() => expect((picker as HTMLButtonElement).disabled).toBe(false));
    const tab = screen.getByRole("tab").closest<HTMLElement>(".terminal-tab")!;
    const original_color = tab.style.getPropertyValue("--host-color");
    fireEvent.click(picker);
    fireEvent.click(screen.getByRole("button", { name: "Blue" }));
    const notifications = await screen.findByRole("button", { name: "Notifications, 1 unread" });
    expect(within(screen.getByRole("log", { name: "Notifications" })).queryByRole("article")).toBeNull();
    expect(tab.style.getPropertyValue("--host-color")).toBe(original_color);
    fireEvent.click(notifications);
    expect(within(screen.getByRole("region", { name: "Notification center" })).getByText("Could not save host color")).toBeTruthy();
  });

  it("switches the sidebar to tasks without changing or remounting workspace tabs", async () => {
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    const tabs = screen.getByRole("navigation", { name: "Workspace tabs" });
    fireEvent.click(screen.getByRole("button", { name: "Tasks" }));
    expect(screen.queryByRole("button", { name: "Add or manage sessions" })).toBeNull();
    expect(screen.getByRole("complementary", { name: "Workspace navigation" }).contains(screen.getByRole("button", { name: "New task definition" }))).toBe(true);
    expect(document.querySelector(".workspace-task-drawer")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Tasks" }));
    expect(screen.getByRole("button", { name: "Tasks" }).getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(screen.getByRole("button", { name: "Hide sidebar" }));
    expect(screen.queryByRole("button", { name: "New task definition" })).toBeNull();
    expect(screen.getByRole("navigation", { name: "Workspace tabs" })).toBe(tabs);
    fireEvent.click(screen.getByRole("button", { name: "Show sidebar" }));
    expect(screen.getByRole("button", { name: "New task definition" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Sessions" }));
    expect(screen.queryByRole("button", { name: "New task definition" })).toBeNull();
    expect(screen.getByRole("button", { name: "Add or manage sessions" })).toBeTruthy();
    expect(screen.getByRole("navigation", { name: "Workspace tabs" })).toBe(tabs);
  });

  const sidebar_hidden_key = "ctmux.desktop.sidebar_hidden";

  it("restores an explicitly hidden sidebar on relaunch and clears the preference when shown", async () => {
    const first = render(<TerminalPage />);
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    fireEvent.click(screen.getByRole("button", { name: "Hide sidebar" }));
    expect(localStorage.getItem(sidebar_hidden_key)).toBe("true");
    first.unmount();

    const second = render(<TerminalPage />);
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    expect(screen.queryByRole("complementary", { name: "Workspace navigation" })).toBeNull();
    shortcut("KeyS");
    expect(screen.getByRole("complementary", { name: "Workspace navigation" })).toBeTruthy();
    expect(localStorage.getItem(sidebar_hidden_key)).toBeNull();
    second.unmount();

    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    expect(screen.getByRole("complementary", { name: "Workspace navigation" })).toBeTruthy();
    expectNoSshActivation();
  });

  it("keeps the sidebar toggle usable when local storage is unavailable", async ({ onTestFinished }) => {
    vi.stubGlobal("localStorage", undefined);
    onTestFinished(() => { vi.unstubAllGlobals(); });
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    fireEvent.click(screen.getByRole("button", { name: "Hide sidebar" }));
    expect(screen.queryByRole("complementary", { name: "Workspace navigation" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Show sidebar" }));
    expect(screen.getByRole("complementary", { name: "Workspace navigation" })).toBeTruthy();
    expectNoSshActivation();
  });

  it("toggles the sidebar from the keyboard while keeping the selected tool and active pane", async () => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("Linux");
    newTabWorkspace();
    render(<TerminalPage />);
    const tab = await screen.findByRole("tab", { name: "source on local", selected: true });
    const pane = screen.getByText("Terminal renderer").closest<HTMLElement>(".view-pane")!;
    const connections = attachment.connect.mock.calls.length;
    fireEvent.click(screen.getByRole("button", { name: "Tasks" }));
    screen.getByRole("button", { name: "New task definition" }).focus();
    expect(screen.getByRole("button", { name: "Hide sidebar" }).title).toBe("Hide sidebar (Ctrl+Shift+S)");
    shortcut("KeyS");
    await waitFor(() => expect(document.activeElement).toBe(pane));
    expect(screen.queryByRole("complementary", { name: "Workspace navigation" })).toBeNull();
    expect(screen.getByRole("button", { name: "Show sidebar" }).title).toBe("Show sidebar (Ctrl+Shift+S)");

    shortcut("KeyS");
    expect(screen.getByRole("button", { name: "Tasks", pressed: true })).toBeTruthy();
    expect(screen.getByRole("button", { name: "New task definition" })).toBeTruthy();
    expect(screen.getByRole("tab", { selected: true })).toBe(tab);
    expect(document.activeElement).toBe(pane);
    expect(attachment.handleInput).not.toHaveBeenCalled();
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it.each(["shortcut", "palette"])("returns from a hidden sidebar to the selected saved tab without connecting (%s)", async (trigger) => {
    render(<TerminalPage />);
    const tab = await screen.findByRole("tab", { name: "remembered on test", selected: true });
    sidebarAction("New shell").focus();
    if (trigger === "palette") {
      shortcut("KeyP");
      fireEvent.change(screen.getByRole("combobox", { name: "Search commands" }), { target: { value: "Hide sidebar" } });
      fireEvent.click(screen.getByRole("option", { name: /Hide sidebar/ }));
    } else {
      shortcut("KeyS");
    }
    await waitFor(() => expect(document.activeElement).toBe(tab));
    expect(screen.queryByRole("complementary", { name: "Workspace navigation" })).toBeNull();
    nativeCommand(COMMAND_IDS.toggleSidebar);
    expect(screen.getByRole("complementary", { name: "Workspace navigation" })).toBeTruthy();
    expect(screen.getByRole("tab", { selected: true })).toBe(tab);
    expect(document.activeElement).toBe(tab);
    expectNoSshActivation();
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it("returns to the toggle when hiding the only sidebar in an empty workspace", async () => {
    const empty = snapshot();
    empty.document.sessions = [];
    empty.document.tabs = [];
    empty.document.active_tab = null;
    api.loadWorkspace.mockResolvedValue(empty);
    render(<TerminalPage />);
    await screen.findByRole("region", { name: "Open a terminal" });
    sidebarAction("New shell").focus();
    shortcut("KeyS");
    const toggle = screen.getByRole("button", { name: "Show sidebar" });
    await waitFor(() => expect(document.activeElement).toBe(toggle));
    shortcut("KeyS");
    expect(document.activeElement).toBe(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expectNoSshActivation();
  });

  it.each(["shown", "hidden"])("shows the sidebar from Focus Mode when previously %s", async (previous) => {
    newTabWorkspace();
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "source on local", selected: true });
    const pane = screen.getByText("Terminal renderer").closest(".view-pane");
    const connections = attachment.connect.mock.calls.length;
    if (previous === "hidden") fireEvent.click(screen.getByRole("button", { name: "Hide sidebar" }));
    nativeCommand(COMMAND_IDS.toggleFocusMode);
    await screen.findByRole("button", { name: "Exit Focus Mode" });
    await waitFor(() => expect(document.activeElement).toBe(pane));
    expect(localStorage.getItem(sidebar_hidden_key)).toBe(previous === "hidden" ? "true" : null);
    shortcut("KeyS");
    expect(localStorage.getItem(sidebar_hidden_key)).toBeNull();
    expect(screen.getByRole("button", { name: "Enter Focus Mode" })).toBeTruthy();
    expect(screen.getByRole("complementary", { name: "Workspace navigation" })).toBeTruthy();
    expect(screen.getByRole("tab", { name: "source on local", selected: true })).toBeTruthy();
    expect(document.activeElement).toBe(pane);
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
    expect(attachment.detach).not.toHaveBeenCalled();
    expect(attachment.handleInput).not.toHaveBeenCalled();
  });

  it("clears resize feedback across session changes, disconnects and hidden workspaces", async () => {
    const session = restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0];
    const live = (columns: number, session_id = session.session_id) => ({
      ...session, session_id, terminal_size_known: true, view_id: undefined,
      terminal_size: { ...session.terminal_size, columns, rows: 24 },
    });
    Object.assign(attachment.state, { phase: "attached", session: live(80) });
    const page = render(<TerminalPage />);
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    const indicator = () => page.container.querySelector(".terminal-grid-indicator");
    const update = (selection: SessionSummary, phase = "attached") => {
      Object.assign(attachment.state, { phase, session: selection });
      page.rerender(<TerminalPage />);
    };
    expect(indicator()).toBeNull();
    update(live(96));
    expect(indicator()?.textContent).toBe("96 × 24");
    update(live(120, "another"));
    expect(indicator()).toBeNull();
    update(live(96));
    expect(indicator()).toBeNull();
    update(live(90));
    expect(indicator()?.textContent).toBe("90 × 24");
    update(live(90), "disconnected");
    expect(indicator()).toBeNull();
    update(live(100));
    expect(indicator()).toBeNull();
    nativeCommand(COMMAND_IDS.about);
    await screen.findByRole("heading", { name: "About ctmux" });
    update(live(80));
    fireEvent.click(screen.getByRole("button", { name: "Back to workspace" }));
    expect(indicator()).toBeNull();
  });

  it("adjusts text from the keyboard without sending input or reconnecting", async () => {
    const session = restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0];
    Object.assign(attachment.state, { phase: "attached", session });
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    const connection_count = attachment.connect.mock.calls.length;
    for (const [code, size] of [["Equal", 14], ["Minus", 13], ["Minus", 12], ["Digit0", 13]] as const) {
      shortcut(code, false);
      const layout = screen.getByRole("button", { name: /^Layout/ });
      fireEvent.click(layout);
      // Layout renders synchronously. The shortcut restores pane focus on
      // the next animation frame, which also dismisses this popover.
      expect(within(screen.getByRole("group", { name: /^Layout/ })).getByText(`${size} px`)).toBeTruthy();
      fireEvent.click(layout);
    }
    expect(attachment.handleInput).not.toHaveBeenCalled();
    expect(attachment.detach).not.toHaveBeenCalled();
    expect(attachment.connect).toHaveBeenCalledTimes(connection_count);
  });

  it("enters Focus Mode from Commands and keeps the same SSH terminal, host and shell Escape", async () => {
    const session = restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0];
    Object.assign(attachment.state, { phase: "attached", session });
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    const terminal = screen.getByText("Terminal renderer");
    const connection_count = attachment.connect.mock.calls.length;
    shortcut("KeyP");
    fireEvent.change(screen.getByRole("combobox", { name: "Search commands" }), { target: { value: "Focus Mode" } });
    fireEvent.click(screen.getByRole("option", { name: /Enter Focus Mode/ }));

    const status = within(screen.getByLabelText("Workspace status"));
    const exit = await status.findByRole("button", { name: "Exit Focus Mode" });
    expect(screen.queryByRole("navigation", { name: "Workspace tabs" })).toBeNull();
    expect(screen.queryByRole("complementary", { name: "Workspace navigation" })).toBeNull();
    expect(screen.getByLabelText("Workspace status").textContent).toContain("test");
    expect(screen.getByText("Terminal renderer")).toBe(terminal);
    expect(fireEvent.keyDown(terminal, { key: "Escape", code: "Escape" })).toBe(true);
    expect(status.getByRole("button", { name: "Exit Focus Mode" })).toBe(exit);
    act(() => terminalSurface.on_input?.(new Uint8Array([27])));
    expect(attachment.handleInput).toHaveBeenCalledWith(new Uint8Array([27]));

    fireEvent.click(status.getByRole("button", { name: "Commands" }));
    fireEvent.change(screen.getByRole("combobox", { name: "Search commands" }), { target: { value: "Focus Mode" } });
    fireEvent.click(screen.getByRole("option", { name: /Exit Focus Mode/ }));
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    expect(screen.getByRole("complementary", { name: "Workspace navigation" })).toBeTruthy();
    expect(screen.getByText("Terminal renderer")).toBe(terminal);
    expect(attachment.detach).not.toHaveBeenCalled();
    expect(attachment.connect).toHaveBeenCalledTimes(connection_count);
  });

  it.each([/^Session details$/, /^Layout/])("resumes the pane on pointer Escape and the footer on keyboard Escape for %s", async (name) => {
    const user = userEvent.setup();
    newTabWorkspace();
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "source on local", selected: true });
    const pane = screen.getByText("Terminal renderer").closest(".view-pane");
    const trigger = screen.getByRole("button", { name });
    const connections = attachment.connect.mock.calls.length;
    await user.click(trigger);
    expect(document.activeElement).toBe(screen.getByRole("group", { name }));
    await user.keyboard("{Escape}");
    await waitFor(() => expect(document.activeElement).toBe(pane));
    trigger.focus();
    await user.keyboard("{Enter}{Escape}");
    expect(document.activeElement).toBe(trigger);
    expect(attachment.handleInput).not.toHaveBeenCalled();
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it.each([
    { phase: "ended", message: "Process exited" },
    { phase: "error", error_code: "session_not_found", message: "Terminal missing" },
    { phase: "disconnected", error_code: "session_not_found", message: "Session missing" },
  ])("returns to retained output from the footer, sidebar and tab without reconnecting ($phase)", async (state) => {
    const user = userEvent.setup();
    newTabWorkspace();
    Object.assign(attachment.state, state);
    render(<TerminalPage />);
    const tab = await screen.findByRole("tab", { name: "source on local", selected: true });
    const pane = screen.getByText("Terminal renderer").closest(".view-pane");
    const close = within(screen.getByLabelText("Workspace status")).getByRole("button", { name: "Close" });
    const row = screen.getByRole("button", { name: / — source$/ });
    const connections = attachment.connect.mock.calls.length;
    for (const control of [close, row, tab]) {
      control.focus();
      await user.keyboard("{Escape}");
      await waitFor(() => expect(document.activeElement).toBe(pane));
    }
    for (const control of [tab, row]) {
      await user.click(control);
      await waitFor(() => expect(document.activeElement).toBe(pane));
    }
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
    expect(attachment.reconnect).not.toHaveBeenCalled();
    expect(attachment.detach).not.toHaveBeenCalled();
    expect(attachment.handleInput).not.toHaveBeenCalled();
  });

  it("opens Session details from Commands without copying and returns Escape to the pane", async () => {
    const user = userEvent.setup();
    const write = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue(undefined);
    newTabWorkspace();
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "source on local", selected: true });
    const pane = screen.getByText("Terminal renderer").closest(".view-pane");
    const connections = attachment.connect.mock.calls.length;
    shortcut("KeyP");
    fireEvent.change(screen.getByRole("combobox", { name: "Search commands" }), { target: { value: "Session details" } });
    await user.keyboard("{Enter}{Enter}");
    const details = screen.getByRole("group", { name: "Session details" });
    expect(document.activeElement).toBe(details);
    await user.tab();
    expect(document.activeElement).toBe(within(details).getByRole("button", { name: "Copy folder path" }));
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("group", { name: "Session details" })).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(pane));
    expect(write).not.toHaveBeenCalled();
    expect(attachment.handleInput).not.toHaveBeenCalled();
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
  });

  it("shows the active session from Commands and returns to the same terminal on Escape", async () => {
    const user = userEvent.setup();
    newTabWorkspace();
    render(<TerminalPage />);
    const tab = await screen.findByRole("tab", { name: "source on local", selected: true });
    const pane = screen.getByText("Terminal renderer").closest(".view-pane");
    const connections = attachment.connect.mock.calls.length;
    await user.click(screen.getByRole("button", { name: "Collapse local" }));
    await user.click(screen.getByRole("button", { name: "Tasks" }));
    await user.click(screen.getByRole("button", { name: "Hide sidebar" }));
    shortcut("KeyP");
    fireEvent.change(screen.getByRole("combobox", { name: "Search commands" }), { target: { value: "Show active session" } });
    await user.keyboard("{Enter}");
    expect(document.activeElement).toBe(await screen.findByRole("button", { name: / — source$/ }));
    expect(localStorage.getItem(sidebar_hidden_key)).toBe("true");
    await user.keyboard("{Escape}");
    await waitFor(() => expect(document.activeElement).toBe(pane));
    expect(screen.getByRole("tab", { selected: true })).toBe(tab);
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
    expect(attachment.detach).not.toHaveBeenCalled();
    expect(attachment.handleInput).not.toHaveBeenCalled();
  });

  it("leaves Focus Mode for the active row with an assigned shortcut", async () => {
    newTabWorkspace();
    api.loadKeybindings.mockResolvedValue({
      path: "keybindings.json", revision: null, document: { schema_version: 1, overrides: [
        { command_id: COMMAND_IDS.showActiveSession, keybinding: { primary: false, alt: true, code: "F2" } },
      ] },
    });
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "source on local", selected: true });
    fireEvent.click(screen.getByRole("button", { name: "Enter Focus Mode" }));
    await screen.findByRole("button", { name: "Exit Focus Mode" });
    fireEvent.keyDown(window, { code: "F2", altKey: true });
    expect(document.activeElement).toBe(screen.getByRole("button", { name: / — source$/ }));
    expect(screen.getByRole("button", { name: "Enter Focus Mode" })).toBeTruthy();
  });

  it("shows the interactive task row without reopening its shell", async () => {
    interactiveTaskWorkspace();
    render(<TerminalPage />);
    const build = await screen.findByRole("tab", { name: "Build on Local" });
    fireEvent.click(build);
    await screen.findByRole("tab", { name: "Build on Local", selected: true });
    const lookups = api.inspectKnownSessions.mock.calls.length;
    const connections = attachment.connect.mock.calls.length;
    nativeCommand(COMMAND_IDS.showActiveSession);
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Build — interactive task" }));
    expect(api.inspectKnownSessions).toHaveBeenCalledTimes(lookups);
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
  });

  it.each(["Sessions row", "Tasks row", "tab", "Enter"])(
    "returns focus to the running task's pane when reselected via %s after arrow browsing",
    async (origin) => {
      const user = userEvent.setup();
      const { task_session } = interactiveTaskWorkspace();
      const page = render(<TerminalPage />);
      const build = await screen.findByRole("tab", { name: "Build on Local" });
      api.inspectKnownSessions.mockResolvedValueOnce([
        { session_id: task_session.session_id, session: task_session, shell_state: null, error: null },
      ]);
      screen.getByRole("tab", { name: "source on local", selected: true }).focus();
      await user.keyboard("{ArrowRight}");
      await waitFor(() => expect(attachment.connect).toHaveBeenCalledWith(
        task_session, expect.objectContaining({ focus_on_connect: false }),
      ));
      // The task tab and the terminal receiving focus have different keys.
      attachment.session_keys.add(sessionKey(task_session));
      Object.assign(attachment.state, { session: task_session, phase: "attached", shell_state: null });
      page.rerender(<TerminalPage />);
      expect(document.activeElement).toBe(build);
      expect(screen.getByRole("tab", { selected: true })).toBe(build);
      if (origin === "Tasks row") await user.click(screen.getByRole("button", { name: "Tasks" }));
      const pane = screen.getByText("Terminal renderer").closest(".view-pane");
      const writes = api.updateWorkspace.mock.calls.length;
      const inspections = api.inspectKnownSessions.mock.calls.length;
      const connections = attachment.connect.mock.calls.length;
      const detaches = attachment.detach.mock.calls.length;

      if (origin === "Enter") await user.keyboard("{Enter}");
      else if (origin === "tab") await user.click(build);
      else await user.click(screen.getByRole("button", {
        name: origin === "Sessions row" ? "Build — interactive task" : "Build running",
      }));

      await waitFor(() => expect(document.activeElement).toBe(pane));
      expect(screen.getByRole("tab", { selected: true })).toBe(build);
      expect(api.updateWorkspace).toHaveBeenCalledTimes(writes);
      expect(api.inspectKnownSessions).toHaveBeenCalledTimes(inspections);
      expect(attachment.connect).toHaveBeenCalledTimes(connections);
      expect(attachment.detach).toHaveBeenCalledTimes(detaches);
      expect(attachment.reconnect).not.toHaveBeenCalled();
      expect(attachment.handleInput).not.toHaveBeenCalled();
    },
  );

  it("opens Session details with a custom shortcut in Focus Mode", async () => {
    newTabWorkspace();
    api.loadKeybindings.mockResolvedValue({
      path: "keybindings.json", revision: null, document: { schema_version: 1, overrides: [
        { command_id: COMMAND_IDS.sessionDetails, keybinding: { primary: false, alt: true, code: "F2" } },
      ] },
    });
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "source on local", selected: true });
    fireEvent.click(screen.getByRole("button", { name: "Enter Focus Mode" }));
    const pane = screen.getByText("Terminal renderer").closest(".view-pane");
    await waitFor(() => expect(document.activeElement).toBe(pane));
    expect(screen.getByRole("button", { name: "Session details" }).title).toContain("F2");
    fireEvent.keyDown(window, { code: "F2", altKey: true });
    expect(document.activeElement).toBe(screen.getByRole("group", { name: "Session details" }));
  });

  it("keeps Session details disabled on an unattached saved tab", async () => {
    render(<TerminalPage />);
    await screen.findByRole("region", { name: "remembered" });
    shortcut("KeyP");
    fireEvent.change(screen.getByRole("combobox", { name: "Search commands" }), { target: { value: "Session details" } });
    const option = screen.getByRole("option", { name: /Session details/ });
    expect(option.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(option);
    expect(screen.queryByRole("group", { name: "Session details" })).toBeNull();
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  it("restores a collapsed sidebar after Focus Mode and leaves the mode when switching to a task", async () => {
    const { saved } = newTabWorkspace();
    saved.document.pinned_tabs = [saved.document.tabs[2]];
    api.loadKeybindings.mockResolvedValue({
      path: "keybindings.json", revision: null, document: { schema_version: 1, overrides: [
        { command_id: COMMAND_IDS.toggleFocusMode, keybinding: { primary: false, alt: true, code: "F2" } },
      ] },
    });
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "source on local", selected: true });
    const order = () => screen.getAllByRole("tab").map((tab) => tab.getAttribute("aria-label"));
    const before = order();
    fireEvent.click(screen.getByRole("button", { name: "Hide sidebar" }));
    fireEvent.keyDown(window, { code: "F2", altKey: true });
    const footer = within(screen.getByLabelText("Workspace status"));
    expect(footer.getByTitle("~/source").textContent).toBe("~/source");
    fireEvent.click(await screen.findByRole("button", { name: "Exit Focus Mode" }));
    expect(footer.getByTitle("~/source").textContent).toBe("~/source");
    expect(screen.getByRole("button", { name: "Show sidebar" })).toBeTruthy();
    expect(order()).toEqual(before);

    fireEvent.click(screen.getByRole("button", { name: "Enter Focus Mode" }));
    const status = within(screen.getByLabelText("Workspace status"));
    act(() => attachment.on_live_output!(sessionKey({ target: { kind: "local" }, session_id: "first" })));
    const switcher = status.getByRole("button", { name: "Switch tab" });
    expect(switcher.getAttribute("aria-description")).toBe("1 tab with unseen output");
    expect(switcher.textContent).toBe("");
    fireEvent.click(switcher);
    const picker = within(await screen.findByRole("dialog", { name: "Switch tab" }));
    const task = picker.getByRole("option", { name: /^Saved task / });
    expect(task.getAttribute("aria-description")).toBe("Pinned tab");
    fireEvent.click(task);
    await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    expect(footer.queryByTitle("~/source")).toBeNull();
    expect(screen.getByRole("button", { name: "Show sidebar" })).toBeTruthy();
    expect(order()).toEqual(before);
    nativeCommand(COMMAND_IDS.toggleFocusMode);
    expect(screen.queryByRole("button", { name: "Exit Focus Mode" })).toBeNull();
  });

  it("keeps navigation available on saved tabs and after opening About from Focus Mode", async () => {
    const page = render(<TerminalPage />);
    await screen.findByRole("region", { name: "remembered" });
    nativeCommand(COMMAND_IDS.toggleFocusMode);
    expect(screen.getByRole("navigation", { name: "Workspace tabs" })).toBeTruthy();
    expect(attachment.connect).not.toHaveBeenCalled();

    const session = restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0];
    Object.assign(attachment.state, { phase: "attached", session });
    page.rerender(<TerminalPage />);
    nativeCommand(COMMAND_IDS.toggleFocusMode);
    await screen.findByRole("button", { name: "Exit Focus Mode" });
    nativeCommand(COMMAND_IDS.about);
    await screen.findByRole("heading", { name: "About ctmux" });
    expect(screen.getByRole("navigation", { name: "Workspace tabs" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Back to workspace" }));
    expect(screen.getByRole("button", { name: "Enter Focus Mode" })).toBeTruthy();
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it.each([
    { phase: "ended", error_code: null },
    { phase: "disconnected", error_code: "session_not_found" },
  ])("keeps Fit on both panes while the primary is retained ($phase) and a sibling is live", async (retained) => {
    const { source } = newTabWorkspace();
    const session = { ...source, terminal_id: "left", view_id: "split" };
    const live: AttachmentViewState = { ...initialAttachmentState(), session, phase: "attached" };
    Object.assign(attachment.state, live, { attachment_id: "primary" });
    attachment.states = [live];
    attachment.session_keys.add(sessionKey(session));
    const page = render(<TerminalPage />);
    await screen.findByRole("tab", { name: "source on local", selected: true });
    const stop = vi.fn();
    const observeGridFit = vi.fn<XtermRenderer["observeGridFit"]>(() => stop);
    const renderer: Pick<XtermRenderer,
      "observeGridFit" | "setViewport" | "observeCellDimensions" | "retainSessions" | "liveCursorRect"
    > = {
      observeGridFit, setViewport: vi.fn(), observeCellDimensions: () => () => {},
      retainSessions: vi.fn(), liveCursorRect: () => undefined,
    };
    act(() => terminalSurface.on_ready!(renderer as XtermRenderer));
    showSplitGrid(session, 160, "1");
    expect(observeGridFit).toHaveBeenCalledWith({ columns: 160, rows: 24 }, expect.any(Number), expect.any(Function));
    act(() => observeGridFit.mock.lastCall![2]({ size: 10, clipped: false }));
    const fit = { name: "Scale to fit window" };
    const sizes = () => screen.getAllByText("Terminal renderer").map((pane) => pane.dataset.fittedSize);
    expect(sizes()).toEqual(["10", "10"]);

    Object.assign(attachment.state, retained, { attachment_id: null });
    attachment.session_state = live;
    page.rerender(<TerminalPage />);
    expect(sizes()).toEqual(["10", "10"]);
    expect(screen.getByRole("button", { ...fit, pressed: true })).toBeTruthy();
    expect(stop).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: /^Layout/ }));
    expect(screen.getByTitle("160 columns by 24 rows")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Scale", pressed: true })).toBeTruthy();
    for (const name of ["Resize", "Take resize control"]) {
      expect(screen.getByRole<HTMLButtonElement>("button", { name }).disabled).toBe(true);
    }
    showSplitGrid(session, 180, "2");
    expect(screen.getByTitle("180 columns by 24 rows")).toBeTruthy();
    expect(document.querySelector(".terminal-grid-indicator")?.textContent).toBe("180 × 24");
    expect(observeGridFit).toHaveBeenLastCalledWith({ columns: 180, rows: 24 }, expect.any(Number), expect.any(Function));
    act(() => observeGridFit.mock.lastCall![2]({ size: 9, clipped: false }));
    expect(sizes()).toEqual(["9", "9"]);

    attachment.session_state = { ...live, phase: "disconnected" };
    attachment.states = [attachment.session_state];
    page.rerender(<TerminalPage />);
    expect(screen.queryByRole("button", fit)).toBeNull();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Scale" }).disabled).toBe(true);
    expect(screen.queryByTitle("180 columns by 24 rows")).toBeNull();
    expect(document.querySelector(".terminal-grid-indicator")).toBeNull();
    expect(sizes()).toEqual([undefined, undefined]);
    expect(stop).toHaveBeenCalledTimes(2);
  });

  it("shows and releases a verified alias owner in this window instead of reporting another client", async () => {
    const selected: SessionSummary = { ...newSession({ kind: "ssh", host_id: "test-id", destination: "test", remote_info: remoteInfo }),
      session_id: "known-id", terminal_id: "primary", view_id: "shared-view" };
    const alias: SessionSummary = { ...selected, terminal_id: "secondary",
      target: { kind: "ssh", host_id: "alias-id", destination: "same-server", remote_info: remoteInfo } };
    Object.assign(attachment.state, { phase: "attached", attachment_id: "primary", session: selected,
      layout_lease: { held: true, owned_by_client: false } });
    const release = vi.fn(async () => {});
    const stop = registerAttachmentControl({ attachmentId: () => "alias-owner", session: () => alias, connection: () => ({ phase: "attached", error_code: null }),
      layoutOwned: () => true, layoutLease: () => ({ held: true, owned_by_client: true }), requestResizeControl: release,
      resizeWithWindow: () => false, toggleResizeWithWindow: async () => {}, enqueueViewportResize: () => {}, proposeViewportSize: () => null,
      reconnect: async () => null, reset: () => {}, setViewZoom: async () => {}, resizeDivider: async () => {}, resizePane: async () => {} });
    attachment.requestResizeControl.mockImplementation((acquire: boolean) => requestSessionResizeControl(selected, acquire, "primary"));
    try {
      render(<TerminalPage />);
      await screen.findByRole("button", { name: "Host actions for test" });
      fireEvent.click(await screen.findByRole("button", { name: /^Layout/ }));
      await screen.findByRole("button", { name: "Release resize control" });
      await waitFor(() => expect(screen.getByRole("button", { name: "Release resize control" }).hasAttribute("disabled")).toBe(false));
      expect(screen.getByLabelText("Resize control status").textContent).toBe("Owned here");
      expect(screen.getByRole("button", { name: "Scale", pressed: true })).toBeTruthy();
      expect(screen.queryByText("OTHER SIZE")).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Release resize control" }));
      await waitFor(() => expect(release).toHaveBeenCalledExactlyOnceWith(false));
      expect(attachment.toggleResizeWithWindow).not.toHaveBeenCalled();
    } finally { cleanup(); stop(); }
  });

  it("remembers and opens a remote shell created while another window restarts local ctmuxd", async () => {
    let finish!: (session: SessionSummary) => void;
    api.createSession.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Host actions for test" });
    fireEvent.click(sidebarAction("New shell"));
    fireEvent.click(screen.getByRole("option", { name: "test" }));
    fireEvent.click(screen.getByRole("button", { name: "Create shell" }));
    await waitFor(() => expect(api.createSession).toHaveBeenCalledOnce());
    const target = api.createSession.mock.calls[0][0].target as ConnectionTarget;
    act(() => nativeEvents.listeners.get(COMPONENT_RESET_EVENT)!({ payload: { scope: "local", host_ids: [], session_ids: [], attachment_ids: [] } }));
    expect(screen.getByRole("dialog")).toBeTruthy();
    const created = newSession(target);
    await act(async () => { finish(created); });
    await waitFor(() => expect(attachment.connect).toHaveBeenCalledWith(created, expect.anything()));
    expect(api.updateWorkspace.mock.calls.some(([, document]) => document.sessions.some((session: { session_id: string }) => session.session_id === created.session_id))).toBe(true);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it.each(["Remove from workspace…", "Terminate session…"])("invalidates %s only when the target host resets", async (action) => {
    const saved = snapshot();
    saved.document.sessions.push({ ...saved.document.sessions[0], host_id: "unused-id", name: "elsewhere" });
    api.loadWorkspace.mockResolvedValue(saved);
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    const reset = (host_id: string) => act(() => nativeEvents.listeners.get(COMPONENT_RESET_EVENT)!({
      payload: { scope: "remote", host_ids: [host_id], session_ids: ["known-id"], attachment_ids: [] },
    }));
    chooseSessionAction("remembered", action);
    const dialog = screen.getByRole("dialog");
    reset("unused-id");
    expect(screen.getByRole("dialog")).toBe(dialog);
    reset("test-id");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(api.killSession).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Session actions for remembered" })).toBeTruthy();
  });

  it("handles committed component resets while About is closed and preserves unrelated host tabs", async () => {
    const saved = snapshot();
    saved.document.sessions.push({ host_id: "unused-id", session_id: "known-id", name: "other environment", last_known_cwd: null, last_known_cwd_display: null });
    saved.document.tabs.push({ host_id: "unused-id", session_id: "known-id" });
    api.loadWorkspace.mockResolvedValue(saved);
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    const affected = restoreWorkspace(saved.document, hostSnapshot().document).sessions.find((session) => session.target.kind === "ssh" && session.target.host_id === "test-id")!;
    expect(api.getComponentVersions).not.toHaveBeenCalled();
    act(() => nativeEvents.listeners.get(COMPONENT_RESET_EVENT)!({ payload: { scope: "remote", host_ids: ["test-id"], session_ids: ["known-id"], attachment_ids: [] } }));
    expect(attachment.forgetRestartedSessions).toHaveBeenCalledWith(new Set([sessionKey(affected)]));
    expect(attachment.resetAfterDaemonRestart).not.toHaveBeenCalled();
    expect(screen.getByRole("tab", { name: "other environment on unused" })).toBeTruthy();
    act(() => nativeEvents.listeners.get(COMPONENT_RESET_EVENT)!({ payload: { scope: "local", host_ids: [], session_ids: [], attachment_ids: [] } }));
    expect(attachment.resetAfterDaemonRestart).toHaveBeenCalledOnce();
    expect(api.executeComponentAction).not.toHaveBeenCalled();
  });

  it.each([
    { page: "About ctmux", origin: "sidebar" },
    { page: "About ctmux", origin: "tab" },
    { page: "Credentials", origin: "sidebar" },
    { page: "Credentials", origin: "tab" },
  ])("returns from $page to the same live shell via its $origin without reopening it", async ({ page, origin }) => {
    const user = userEvent.setup();
    const session = restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0];
    Object.assign(attachment.state, { phase: "attached", session });
    attachment.session_keys.add(sessionKey(session));
    render(<TerminalPage />);
    const tab = await screen.findByRole("tab", { name: "remembered on test", selected: true });
    const pane = screen.getByText("Terminal renderer").closest<HTMLElement>(".view-pane")!;
    const canvas = pane.closest<HTMLElement>(".terminal-workspace")!;
    fireEvent.click(sidebarAction(page));
    await screen.findByRole("heading", { name: page });
    expect(canvas.hidden).toBe(true);
    const writes = api.updateWorkspace.mock.calls.length;

    await user.click(origin === "tab" ? tab : screen.getByRole("button", { name: / — remembered$/ }));

    await waitFor(() => expect(document.activeElement).toBe(pane));
    expect(canvas.hidden).toBe(false);
    expect(screen.queryByRole("heading", { name: page })).toBeNull();
    expect(screen.getByRole("tab", { selected: true })).toBe(tab);
    expect(api.updateWorkspace).toHaveBeenCalledTimes(writes);
    expect(attachment.detach).not.toHaveBeenCalled();
    expectNoSshActivation();
  });

  it("opens About from sidebar settings and the native menu without remounting or disconnecting the terminal", async () => {
    const page = render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    const terminal = page.container.querySelector(".terminal-workspace")!;
    const updates_before = api.updateWorkspace.mock.calls.length;
    fireEvent.click(sidebarAction("About ctmux"));
    await screen.findByRole("heading", { name: "About ctmux" });
    await waitFor(() => expect(api.getComponentVersions).toHaveBeenCalledOnce());
    expect(page.container.querySelector(".terminal-workspace")).toBe(terminal);
    expect(terminal.hasAttribute("hidden")).toBe(true);
    expect(attachment.detach).not.toHaveBeenCalled();
    expect(api.updateWorkspace).toHaveBeenCalledTimes(updates_before);
    fireEvent.click(screen.getByRole("button", { name: "Back to workspace" }));
    expect(terminal.hasAttribute("hidden")).toBe(false);
    nativeCommand(COMMAND_IDS.about);
    await screen.findByRole("heading", { name: "About ctmux" });
    expect(page.container.querySelector(".terminal-workspace")).toBe(terminal);
    fireEvent.click(screen.getByRole("button", { name: "VPN" }));
    expect(screen.queryByRole("heading", { name: "About ctmux" })).toBeNull();
    expect(terminal.hasAttribute("hidden")).toBe(false);
  });

  it("opens Credentials from sidebar settings and the native menu while preserving the workspace", async () => {
    const session = restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0];
    Object.assign(attachment.state, { phase: "attached", session });
    const page = render(<TerminalPage />);
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    const terminal = page.container.querySelector(".terminal-workspace")!;
    expect(api.listSavedCredentials).not.toHaveBeenCalled();
    fireEvent.click(sidebarAction("Credentials"));
    await screen.findByRole("heading", { name: "Credentials" });
    await waitFor(() => expect(api.listSavedCredentials).toHaveBeenCalled());
    expect(api.listSavedCredentials.mock.calls[api.listSavedCredentials.mock.calls.length - 1][0]).toEqual(expect.arrayContaining([
      expect.objectContaining({ name: "test", target: expect.objectContaining({ kind: "ssh", host_id: "test-id" }) }),
    ]));
    expect(page.container.querySelector(".terminal-workspace")).toBe(terminal);
    expect(terminal.hasAttribute("hidden")).toBe(true);
    expect(attachment.detach).not.toHaveBeenCalled();
    expect(api.forgetSshCredentials).not.toHaveBeenCalled();
    expect(api.forgetSavedCredential).not.toHaveBeenCalled();
    act(() => terminalSurface.on_input?.(new Uint8Array([65])));
    expect(attachment.handleInput).not.toHaveBeenCalled();
    nativeCommand(COMMAND_IDS.about);
    await screen.findByRole("heading", { name: "About ctmux" });
    expect(screen.queryByRole("heading", { name: "Credentials" })).toBeNull();
    nativeCommand(COMMAND_IDS.credentials);
    await screen.findByRole("heading", { name: "Credentials" });
    expect(screen.queryByRole("heading", { name: "About ctmux" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Back to workspace" }));
    expect(terminal.hasAttribute("hidden")).toBe(false);
    expect(page.container.querySelector(".terminal-workspace")).toBe(terminal);
    act(() => terminalSurface.on_input?.(new Uint8Array([65])));
    expect(attachment.handleInput).toHaveBeenCalledWith(new Uint8Array([65]));
  });

  it("opens Credentials from the command palette", async () => {
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    shortcut("KeyP");
    fireEvent.change(screen.getByRole("combobox", { name: "Search commands" }), { target: { value: "Credentials" } });
    fireEvent.click(screen.getByRole("option", { name: /Credentials/ }));
    await screen.findByRole("heading", { name: "Credentials" });
    expect(screen.queryByRole("combobox", { name: "Search commands" })).toBeNull();
  });

  it("opens About from the command palette", async () => {
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    shortcut("KeyP");
    fireEvent.change(screen.getByRole("combobox", { name: "Search commands" }), { target: { value: "About ctmux" } });
    fireEvent.click(screen.getByRole("option", { name: /About ctmux/ }));
    await screen.findByRole("heading", { name: "About ctmux" });
    expect(api.getComponentVersions).toHaveBeenCalledOnce();
    expect(screen.queryByRole("combobox", { name: "Search commands" })).toBeNull();
  });

  it("opens component updates from a remote protocol mismatch without probing or restarting automatically", async () => {
    const session = restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0];
    Object.assign(attachment.state, {
      phase: "error", session, error_code: "protocol_version_mismatch",
      message: "client requested protocol version 10; this daemon supports 9",
    });
    render(<TerminalPage />);
    const banner = await screen.findByRole("status", { name: "Session connection" });
    expect(banner.closest(".terminal-pane")).toBeTruthy();
    fireEvent.click(within(banner).getByRole("button", { name: "Update remote components" }));
    await screen.findByRole("dialog", { name: "Update components" });
    expect(screen.queryByRole("radio", { name: /ctl-agent only/ })).toBeNull();
    expect(screen.getByRole("button", { name: "Update" })).toBeTruthy();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.restartLocalDaemon).not.toHaveBeenCalled();
  });

  it("requires the existing restart confirmation for a local protocol mismatch", async () => {
    Object.assign(attachment.state, {
      phase: "error", session: newSession(), error_code: "protocol_version_mismatch",
      message: "client requested protocol version 10; this daemon supports 9",
    });
    render(<TerminalPage />);
    const banner = await screen.findByRole("status", { name: "Session connection" });
    fireEvent.click(within(banner).getByRole("button", { name: "Restart local daemon" }));
    expect(screen.getByRole("dialog")).toBeTruthy();
    expect(api.restartLocalDaemon).not.toHaveBeenCalled();
    expect(screen.queryByRole("option", { name: /Update remote components/ })).toBeNull();
  });

  it("dispatches a notification retry to its attachment without selecting a session", async () => {
    const session = restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0];
    Object.assign(attachment.state, {
      phase: "error", session, error_code: "ssh_connection_failed", message: "Connection lost",
    });
    attachment.reconnect.mockResolvedValue(undefined);
    render(<TerminalPage />);
    const card = await screen.findByRole("article", { name: "Session connection failed" });
    const retry = within(card).getByRole("button", { name: "Reconnect" });
    await waitFor(() => expect((retry as HTMLButtonElement).disabled).toBe(false));
    const previous_connects = attachment.connect.mock.calls.length;
    fireEvent.click(retry);
    expect(attachment.reconnect).toHaveBeenCalledOnce();
    expect(attachment.connect).toHaveBeenCalledTimes(previous_connects);
    expect(screen.queryByRole("article", { name: "Session connection failed" })).toBeNull();
  });

  it.each(["banner", "notification"])("connects the exact runtime host before a %s reconnect, without opening another tab", async (source) => {
    const catalog = hostSnapshot();
    catalog.document.hosts[0].connection_methods.push({
      method_id: "preferred", name: "Preferred route", target: { kind: "ssh", destination: "preferred.example" },
    });
    catalog.document.hosts[0].preferred_method_id = "preferred";
    api.loadHosts.mockResolvedValue(catalog);
    const session = { ...restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0], terminal_id: "side-pane" };
    Object.assign(attachment.state, {
      phase: "error",
      session,
      error_code: source === "banner" ? "ssh_authentication_required" : "ssh_connection_failed",
      message: source === "banner" ? "Authentication expired" : "Connection lost",
    });
    let connected = false;
    api.sshConnectionStatus.mockImplementation(async () => ({ connected, manually_disconnected: false }));
    let finish!: () => void;
    api.probeSshHost.mockImplementationOnce(() => new Promise((resolve) => {
      finish = () => { connected = true; resolve(remoteInfo); };
    }));
    const resumed = vi.fn();
    attachment.reconnect.mockImplementationOnce(async () => {
      if (await manualReconnect.request!(session.target, new AbortController().signal)) resumed(session.terminal_id);
    });
    render(<TerminalPage />);
    let retry: HTMLElement;
    if (source === "notification") {
      const card = await screen.findByRole("article", { name: "Session connection failed" });
      retry = within(card).getByRole("button", { name: "Reconnect" });
    } else {
      retry = await screen.findByRole("button", { name: "Reconnect" });
      expect((retry as HTMLButtonElement).disabled).toBe(false);
      expect(screen.getByRole("button", { name: "Notifications" })).toBeTruthy();
      const log = screen.getByRole("log", { name: "Notifications" });
      expect(within(log).queryByRole("article")).toBeNull();
    }
    fireEvent.click(retry);
    await screen.findByRole("dialog", { name: "Connecting to host" });
    expect(api.probeSshHost).toHaveBeenCalledExactlyOnceWith(session.target, expect.any(String), expect.any(Function));
    expect(resumed).not.toHaveBeenCalled();
    await act(async () => finish());
    await waitFor(() => expect(resumed).toHaveBeenCalledExactlyOnceWith("side-pane"));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
    expect(api.disconnectSshHost).not.toHaveBeenCalled();
  });

  it("cancels the host step of Reconnect and ignores late authentication success", async () => {
    const session = restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0];
    Object.assign(attachment.state, { phase: "error", session, error_code: "ssh_authentication_required", message: "Authentication expired" });
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: false });
    let finish!: () => void;
    api.probeSshHost.mockImplementationOnce(() => new Promise((resolve) => { finish = () => resolve(remoteInfo); }));
    const resumed = vi.fn();
    attachment.reconnect.mockImplementationOnce(async () => {
      if (await manualReconnect.request!(session.target, new AbortController().signal)) resumed();
    });
    render(<TerminalPage />);
    fireEvent.click(await screen.findByRole("button", { name: "Reconnect" }));
    const dialog = await screen.findByRole("dialog", { name: "Connecting to host" });
    await waitFor(() => expect(api.probeSshHost).toHaveBeenCalledOnce());
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await act(async () => finish());
    expect(api.cancelSshProbe).toHaveBeenCalled();
    expect(resumed).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(api.disconnectSshHost).not.toHaveBeenCalled();
  });

  it("discovers a CLI VPN before opening the VPN panel", async () => {
    api.vpnStatus.mockResolvedValue({ connections: [{
      vpn_id: "sample-vpn", state: "connected", running: true, connection_id: null,
      vpn_url: "https://vpn.example.test", username: "cli-user",
      endpoint: "socks5h://127.0.0.1:49152", container_name: "sample-vpn",
    }], supports_multiple: true });
    render(<TerminalPage />);
    const vpn_tab = await screen.findByRole("button", { name: "VPN" });
    await waitFor(() => expect(vpn_tab.getAttribute("aria-description")).toBe("Connected"));
    expect(screen.getByRole("complementary", { name: "ctmux sessions" })).toBeTruthy();
    fireEvent.click(vpn_tab);
    expect(await screen.findByText("https://vpn.example.test")).toBeTruthy();
    expect(screen.getByText("cli-user")).toBeTruthy();
    expect(screen.getByText("socks5h://127.0.0.1:49152")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Disconnect VPN" })).toBeTruthy();
    expect(api.connectVpn).not.toHaveBeenCalled();
  });

  it("keeps the switch off and the VPN badge clear from local release through heartbeat expiry", async () => {
    const office = { connection_id: "office", name: "Office", url: "https://vpn.example.test", username: "sample", has_password: true };
    const active = {
      vpn_id: "office", connection_id: "office", state: "connected", running: true,
      endpoint: "sample-proxy", container_name: "sample", shared_container: true, locally_connected: true,
    };
    const released = { ...active, locally_connected: false };
    api.loadVpnConnections.mockResolvedValue({ revision: "one", connections: [office] });
    api.vpnStatus.mockResolvedValue({ supports_multiple: true, connections: [active] });
    api.stopVpn.mockImplementationOnce(async () => {
      const snapshot = { supports_multiple: true, connections: [released] };
      api.vpnStatus.mockResolvedValue(snapshot);
      return { ...released, message: "The shared container can run until the last heartbeat expires.", snapshot };
    });
    render(<TerminalPage />);
    const vpn = await screen.findByRole("button", { name: "VPN" });
    fireEvent.click(vpn);
    fireEvent.click(await screen.findByRole("button", { name: "Disconnect Office" }));
    const row = within(screen.getByRole("region", { name: "Office" }));
    const off = await row.findByRole("button", { name: "Join Office" });
    expect(api.stopVpn).toHaveBeenCalledExactlyOnceWith("office");
    expect(off.matches(".vpn-switch:not(.on)")).toBe(true);
    expect(row.getByText("Disconnected")).toBeTruthy();
    expect(row.queryByText(/shared/i)).toBeNull();
    expect(vpn.getAttribute("aria-description")).toBe("Disconnected");
    expect(vpn.querySelector(".vpn-activity-indicator")).toBeNull();
    fireEvent.click(row.getByRole("button", { name: "Details for Office" }));
    expect(screen.getByText("sample-proxy")).toBeTruthy();
    const refresh = screen.getByRole("button", { name: "Refresh VPN" });
    await act(async () => fireEvent.click(refresh));
    expect(row.getByRole("button", { name: "Join Office" })).toBe(off);
    off.focus();
    api.vpnStatus.mockResolvedValue({ supports_multiple: true, connections: [] });
    await act(async () => fireEvent.click(refresh));
    expect(row.getByRole("button", { name: "Connect Office" })).toBe(off);
    expect(document.activeElement).toBe(off);
    expect(row.getByText("Disconnected")).toBeTruthy();
    expect(screen.queryByText("sample-proxy")).toBeNull();
    expect(vpn.getAttribute("aria-description")).toBe("Disconnected");
    expect(api.connectVpn).not.toHaveBeenCalled();
  });

  it("shows concurrent CLI VPNs and disconnects only the selected item", async () => {
    const first = {
      vpn_id: "sample-alpha", state: "connected", running: true, connection_id: null,
      vpn_url: "https://alpha.example.test", username: "alpha-user",
      endpoint: "socks5h://127.0.0.1:49152", container_name: "sample-alpha",
    };
    const second = {
      ...first, vpn_id: "sample-bravo", vpn_url: "https://bravo.example.test",
      username: "bravo-user", endpoint: "socks5h://127.0.0.1:49153", container_name: "sample-bravo",
    };
    api.vpnStatus.mockResolvedValue({ connections: [first, second], supports_multiple: true });
    api.stopVpn.mockImplementation(async () => {
      api.vpnStatus.mockResolvedValue({ connections: [second], supports_multiple: true });
      return { ...first, state: "stopped", running: false, endpoint: null };
    });
    render(<TerminalPage />);
    const vpn_tab = await screen.findByRole("button", { name: "VPN" });
    await waitFor(() => expect(vpn_tab.getAttribute("aria-description")).toBe("2 active VPNs"));
    fireEvent.click(vpn_tab);
    const items = screen.getAllByRole("region", { name: "Connected VPN" });
    const first_item = items.find((item) => within(item).queryByText(first.endpoint));
    expect(first_item).toBeTruthy();
    fireEvent.click(within(first_item!).getByRole("button", { name: "Disconnect VPN" }));
    await waitFor(() => expect(api.stopVpn).toHaveBeenCalledWith("sample-alpha"));
    await waitFor(() => expect(screen.queryByText(first.endpoint)).toBeNull());
    expect(screen.getByText(second.endpoint)).toBeTruthy();
    expect(screen.getByText("bravo-user")).toBeTruthy();
    expect(vpn_tab.getAttribute("aria-description")).toBe("Connected");
  });

  it("opens the VPN editor outside the inert workspace and remembers the VPN tab", async () => {
    const page = render(<StrictMode><TerminalPage /></StrictMode>);
    await screen.findByRole("button", { name: "Connect host" });
    expect(api.loadVpnConnections).toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "VPN" }));
    await screen.findByText("No saved VPN connections.");
    expect(api.vpnStatus).toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Add VPN connection" }));
    const editor = screen.getByRole("dialog", { name: "Add VPN connection" });
    expect(document.querySelector("main")?.hasAttribute("inert")).toBe(true);
    expect(editor.closest("main")).toBeNull();
    shortcut("KeyP");
    nativeCommand(COMMAND_IDS.close);
    expect(screen.getAllByRole("dialog")).toEqual([editor]);
    fireEvent.keyDown(editor, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.querySelector("main")?.hasAttribute("inert")).toBe(false);
    await waitFor(() => expect(api.updateWorkspace.mock.calls.slice(-1)[0]?.[1].sidebar_view).toBe("vpn"));
    page.unmount();
    expect(api.connectVpn).not.toHaveBeenCalled();
    expect(api.stopVpn).not.toHaveBeenCalled();
  });

  it("switches sidebar tabs and keeps an incomplete draft after dismissal and relaunch", async () => {
    const first = render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    fireEvent.click(screen.getByRole("button", { name: "Tasks" }));
    expect(screen.queryByRole("button", { name: "Add or manage sessions" })).toBeNull();
    const existingTabs = within(
      screen.getByRole("navigation", { name: "Workspace tabs" }),
    ).getAllByRole("tab").length;
    fireEvent.click(
      screen.getByRole("button", { name: "New task definition" }),
    );
    const editor = screen.getByRole("dialog", { name: "Create task" });
    fireEvent.change(within(editor).getByRole("textbox", { name: "Name" }), {
      target: { value: "Half written" },
    });
    fireEvent.change(
      within(editor).getByRole("textbox", { name: "Working directory" }),
      { target: { value: "unfinished/path" } },
    );
    fireEvent.keyDown(editor, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(
      within(
        screen.getByRole("navigation", { name: "Workspace tabs" }),
      ).getAllByRole("tab"),
    ).toHaveLength(existingTabs);
    await waitFor(() => {
      const document = api.updateWorkspace.mock.calls.slice(
        -1,
      )[0]?.[1] as WorkspaceDocument;
      expect(document.task_drafts?.[0].definition).toMatchObject({
        name: "Half written",
        program: "",
        working_directory: "unfinished/path",
      });
    });
    const persisted = api.updateWorkspace.mock.calls.slice(
      -1,
    )[0]![1] as WorkspaceDocument;
    expect(persisted.task_definitions).toBeUndefined();
    expect(
      api.taskRequest.mock.calls.every(
        ([request]) => request.type === "list_tasks",
      ),
    ).toBe(true);
    first.unmount();
    api.loadWorkspace.mockResolvedValue({
      revision: "saved-draft",
      document: persisted,
    });
    render(<TerminalPage />);
    fireEvent.click(
      await screen.findByRole("button", { name: "Resume draft Half written" }),
    );
    expect(
      (
        screen.getByRole("textbox", {
          name: "Name",
        }) as HTMLInputElement
      ).value,
    ).toBe("Half written");
    expect(
      (screen.getByRole("textbox", { name: "Executable" }) as HTMLInputElement)
        .value,
    ).toBe("");
    fireEvent.click(screen.getByRole("button", { name: "Close task editor" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Sessions" }));
    expect(screen.getByRole("button", { name: "Add or manage sessions" })).toBeDefined();
  });

  it("creates a definition explicitly from the autosaved draft without starting a task", async () => {
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    fireEvent.click(screen.getByRole("button", { name: "Tasks" }));
    fireEvent.click(
      screen.getByRole("button", { name: "New task definition" }),
    );
    fireEvent.change(screen.getByRole("textbox", { name: "Name" }), {
      target: { value: "Build" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "Executable" }), {
      target: { value: "cargo" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Create definition" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const document = api.updateWorkspace.mock.calls.slice(
      -1,
    )[0][1] as WorkspaceDocument;
    expect(document.task_definitions).toBeUndefined();
    expect(api.saveTaskDefinition.mock.calls[0][3]).toMatchObject({
      name: "Build",
      program: "cargo",
    });
    expect(document.task_drafts).toEqual([]);
    expect(document.task_references).toEqual([]);
    expect(
      api.taskRequest.mock.calls.every(
        ([request]) => request.type === "list_tasks",
      ),
    ).toBe(true);
  });

  it("generates a name when creating a definition with a blank name", async () => {
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    fireEvent.click(screen.getByRole("button", { name: "Tasks" }));
    fireEvent.click(screen.getByRole("button", { name: "New task definition" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Command line" }), {
      target: { value: "cargo build" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Create definition" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const document = api.updateWorkspace.mock.calls.slice(-1)[0][1] as WorkspaceDocument;
    expect(api.saveTaskDefinition.mock.calls[0][3].name).toMatch(/^cargo-default-[a-z]+$/);
    expect(document.task_drafts).toEqual([]);
  });

  it("parses command input and preserves unfinished quoting on dismissal", async () => {
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    fireEvent.click(screen.getByRole("button", { name: "Tasks" }));
    fireEvent.click(
      screen.getByRole("button", { name: "New task definition" }),
    );
    fireEvent.change(screen.getByRole("textbox", { name: "Command line" }), {
      target: { value: 'cargo run --bin "api server"' },
    });
    expect(
      (screen.getByRole("textbox", { name: "Executable" }) as HTMLInputElement)
        .value,
    ).toBe("cargo");
    expect(
      (screen.getByRole("textbox", { name: "Argument 3" }) as HTMLInputElement)
        .value,
    ).toBe("api server");
    fireEvent.change(screen.getByRole("textbox", { name: "Command line" }), {
      target: { value: 'cargo "unfinished' },
    });
    fireEvent.click(screen.getByRole("button", { name: "Close task editor" }));
    fireEvent.click(
      screen.getByRole("button", { name: "Resume draft Untitled task" }),
    );
    expect(
      (
        screen.getByRole("textbox", {
          name: "Command line",
        }) as HTMLInputElement
      ).value,
    ).toBe('cargo "unfinished');
    fireEvent.click(screen.getByRole("button", { name: "Create definition" }));
    expect(screen.getByRole("dialog", { name: "Create task" })).toBeDefined();
    await waitFor(() => {
      const document = api.updateWorkspace.mock.calls.slice(
        -1,
      )[0][1] as WorkspaceDocument;
      expect(document.task_drafts?.[0].command_line).toBe('cargo "unfinished');
      expect(document.task_definitions).toBeUndefined();
    });
  });

  it("keeps a dirty draft's revision across external refresh and requires explicit reload after a conflict", async () => {
    const scope = { kind: "global" as const };
    const original = { definition_id: "shared-build", revision: "r1", definition: { name: "Build", program: "cargo", arguments: ["build"], working_directory: null, execution_mode: "background" as const } };
    api.loadTaskDefinitions.mockResolvedValue({ scope, path: "/shared/tasks.json", definitions: [original] });
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    fireEvent.click(screen.getByRole("button", { name: "Tasks" }));
    fireEvent.click(await screen.findByText("Build"));
    fireEvent.change(screen.getByRole("textbox", { name: "Name" }), { target: { value: "My draft" } });

    const external = { ...original, revision: "r2", definition: { ...original.definition, name: "CLI edit" } };
    api.loadTaskDefinitions.mockResolvedValue({ scope, path: "/shared/tasks.json", definitions: [external] });
    fireEvent(window, new Event("focus"));
    await screen.findByText("CLI edit");
    expect((screen.getByRole("textbox", { name: "Name" }) as HTMLInputElement).value).toBe("My draft");
    api.saveTaskDefinition.mockRejectedValueOnce({ code: "definition_conflict", message: "Definition revision conflict." });
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
    await screen.findAllByText("Definition revision conflict.");
    expect(api.saveTaskDefinition).toHaveBeenLastCalledWith(scope, "shared-build", "r1", expect.objectContaining({ name: "My draft" }));
    const draftDocument = api.updateWorkspace.mock.calls.slice(-1)[0][1] as WorkspaceDocument;
    expect(draftDocument.task_drafts?.[0]).toMatchObject({ scope, base_revision: "r1", definition: { name: "My draft" } });
    expect(draftDocument.task_definitions).toBeUndefined();

    fireEvent.click(screen.getByRole("button", { name: "Reload latest definition…" }));
    fireEvent.click(screen.getByRole("button", { name: "Replace draft with latest" }));
    await waitFor(() => expect((screen.getByRole("textbox", { name: "Name" }) as HTMLInputElement).value).toBe("CLI edit"));
    fireEvent.change(screen.getByRole("textbox", { name: "Name" }), { target: { value: "Reviewed edit" } });
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(api.saveTaskDefinition).toHaveBeenLastCalledWith(scope, "shared-build", "r2", expect.objectContaining({ name: "Reviewed edit" }));
  });

  it.each(["Build", "Test"])("keeps a reopened %s editor open when an earlier save completes", async (next) => {
    const scope = { kind: "global" as const };
    const original: SavedTaskDefinition = { definition_id: "build", revision: "r1", definition: { name: "Build", program: "cargo", arguments: ["build"], working_directory: null, execution_mode: "background" } };
    const other = { ...original, definition_id: "test", definition: { ...original.definition, name: "Test" } };
    api.loadTaskDefinitions.mockResolvedValue({ scope, path: "/shared/tasks.json", definitions: [original, other] });
    let finish!: (value: SavedTaskDefinition) => void;
    api.saveTaskDefinition.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    fireEvent.click(screen.getByRole("button", { name: "Tasks" }));
    fireEvent.click(await screen.findByText("Build"));
    fireEvent.change(screen.getByRole("textbox", { name: "Name" }), { target: { value: "Saved build" } });
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() => expect(api.saveTaskDefinition).toHaveBeenCalledOnce());
    fireEvent.click(screen.getByRole("button", { name: "Close task editor" }));
    fireEvent.click(screen.getByText(next));
    await act(async () => { finish({ ...original, revision: "r2", definition: { ...original.definition, name: "Saved build" } }); });
    await waitFor(() => expect((screen.getByRole("button", { name: "Save changes" }) as HTMLButtonElement).disabled).toBe(false));
    expect(screen.getByRole("dialog", { name: "Edit task definition" })).toBeDefined();
    expect((screen.getByRole("textbox", { name: "Name" }) as HTMLInputElement).value).toBe(next === "Build" ? "Saved build" : "Test");
  });

  it("requires an absolute project folder and keeps a resumed draft pinned to that source", async () => {
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    fireEvent.click(screen.getByRole("button", { name: "Tasks" }));
    fireEvent.change(screen.getByRole("combobox", { name: "Definition source" }), { target: { value: "project" } });
    fireEvent.change(screen.getByRole("textbox", { name: "Project folder" }), { target: { value: "relative/project" } });
    fireEvent.click(screen.getByRole("button", { name: "Open project definitions" }));
    expect(screen.getByText("Enter an absolute project folder path.")).toBeDefined();
    expect(api.loadTaskDefinitions.mock.calls.every(([scope]) => scope.kind === "global")).toBe(true);
    fireEvent.change(screen.getByRole("textbox", { name: "Project folder" }), { target: { value: "/work/project" } });
    fireEvent.click(screen.getByRole("button", { name: "Open project definitions" }));
    const project = { kind: "project", project_root: "/work/project" };
    await waitFor(() => expect(api.loadTaskDefinitions).toHaveBeenCalledWith(project));
    fireEvent.click(screen.getByRole("button", { name: "New task definition" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Name" }), { target: { value: "Project build" } });
    fireEvent.change(screen.getByRole("textbox", { name: "Command line" }), { target: { value: "cargo build" } });
    fireEvent.click(screen.getByRole("button", { name: "Close task editor" }));
    fireEvent.change(screen.getByRole("combobox", { name: "Definition source" }), { target: { value: "global" } });
    fireEvent.click(screen.getByRole("button", { name: "Resume draft Project build" }));
    fireEvent.click(screen.getByRole("button", { name: "Create definition" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(api.saveTaskDefinition).toHaveBeenLastCalledWith(project, expect.any(String), null, expect.objectContaining({ name: "Project build" }));
    const document = api.updateWorkspace.mock.calls.slice(-1)[0][1] as WorkspaceDocument;
    expect(document.task_definition_scope).toEqual({ kind: "global" });
    expect(document.task_definitions).toBeUndefined();
  });

  it("deletes through the shared store using the opened revision and retains the draft on conflict", async () => {
    const scope = { kind: "global" as const };
    const saved = { definition_id: "shared-build", revision: "r1", definition: { name: "Build", program: "cargo", arguments: [], working_directory: null, execution_mode: "background" as const } };
    api.loadTaskDefinitions.mockResolvedValue({ scope, path: "/shared/tasks.json", definitions: [saved] });
    api.removeTaskDefinition.mockRejectedValue({ code: "definition_conflict", message: "The definition changed before deletion." });
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    fireEvent.click(screen.getByRole("button", { name: "Tasks" }));
    fireEvent.click(await screen.findByText("Build"));
    fireEvent.change(screen.getByRole("textbox", { name: "Name" }), { target: { value: "Unfinished edit" } });
    fireEvent.click(screen.getByRole("button", { name: "Delete definition…" }));
    fireEvent.click(screen.getByRole("button", { name: "Delete definition" }));
    await screen.findAllByText("The definition changed before deletion.");
    expect(api.removeTaskDefinition).toHaveBeenCalledWith(scope, saved.definition_id, "r1");
    expect((screen.getByRole("textbox", { name: "Name" }) as HTMLInputElement).value).toBe("Unfinished edit");
    expect((api.updateWorkspace.mock.calls.slice(-1)[0][1] as WorkspaceDocument).task_drafts?.[0].base_revision).toBe("r1");
  });

  it("restarts ctl-taskd from the palette and prevents duplicate requests while pending", async () => {
    let finish!: () => void;
    api.restartTaskDaemon.mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          finish = resolve;
        }),
    );
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    shortcut("KeyP");
    fireEvent.change(
      screen.getByRole("combobox", { name: "Search commands" }),
      {
        target: { value: "Restart ctl-taskd" },
      },
    );
    fireEvent.click(screen.getByRole("option", { name: /Restart ctl-taskd/ }));
    await within(screen.getByLabelText("Workspace status")).findByText("Restarting ctl-taskd…");
    expect(within(screen.getByRole("log", { name: "Notifications" })).queryByRole("article")).toBeNull();
    nativeCommand(COMMAND_IDS.restartTaskDaemon, 2);
    expect(api.restartTaskDaemon).toHaveBeenCalledTimes(1);
    await act(async () => {
      finish();
    });
    await screen.findByText("ctl-taskd restarted.");
    expect(api.taskRequest).toHaveBeenCalledWith({ type: "list_tasks" });
    expect(api.restartLocalDaemon).not.toHaveBeenCalled();
  });

  it("shows ctl-taskd restart errors as notifications without stale progress cards", async () => {
    api.restartTaskDaemon.mockRejectedValueOnce(
      new Error("Stop active tasks before restarting ctl-taskd."),
    );
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    nativeCommand(COMMAND_IDS.restartTaskDaemon);
    await screen.findByText("Stop active tasks before restarting ctl-taskd.");
    expect(screen.queryByText("ctl-taskd restarted.")).toBeNull();
    expect(screen.queryByText("Restarting ctl-taskd…")).toBeNull();
  });

  it("reviews hidden cards from Tasks, keeps dismissed errors dismissed, and resets history on remount", async () => {
    api.restartTaskDaemon.mockRejectedValueOnce(new Error("Stop active tasks before restarting ctl-taskd."));
    const page = render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    nativeCommand(COMMAND_IDS.restartTaskDaemon);
    await screen.findByText("Stop active tasks before restarting ctl-taskd.");
    fireEvent.click(screen.getByRole("button", { name: "Hide Could not restart task daemon notification" }));
    expect(screen.queryByText("Stop active tasks before restarting ctl-taskd.")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Notifications, 1 unread" }));
    const center = screen.getByRole("region", { name: "Notification center" });
    expect(within(center).getByText("Stop active tasks before restarting ctl-taskd.")).toBeTruthy();
    fireEvent.click(within(center).getByRole("button", { name: "Dismiss Could not restart task daemon notification" }));
    fireEvent.click(screen.getByRole("button", { name: "Hide notification center" }));
    fireEvent.click(screen.getByRole("button", { name: "Sessions" }));
    fireEvent.click(screen.getByRole("button", { name: "Tasks" }));
    expect(screen.queryByText("Stop active tasks before restarting ctl-taskd.")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Notifications" }));
    expect(screen.getByText("No notifications")).toBeTruthy();
    page.unmount();
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    fireEvent.click(screen.getByRole("button", { name: "Notifications" }));
    expect(screen.getByText("No notifications")).toBeTruthy();
  });

  it("opens the notification center through the command palette and restores focus on Escape", async () => {
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    shortcut("KeyP");
    fireEvent.change(screen.getByRole("combobox", { name: "Search commands" }), { target: { value: "Show Notifications" } });
    fireEvent.click(screen.getByRole("option", { name: /Show Notifications/ }));
    const center = await screen.findByRole("region", { name: "Notification center" });
    expect(document.activeElement).toBe(center);
    fireEvent.keyDown(window, { code: "Escape" });
    expect(screen.queryByRole("region", { name: "Notification center" })).toBeNull();
  });

  it("selects an existing background tab from a notification without reopening the attachment", async () => {
    const { source, saved } = newTabWorkspace();
    api.loadWorkspace.mockResolvedValue({
      ...saved,
      document: { ...saved.document, active_tab: { host_id: "local", session_id: "first" } },
    });
    attachment.session_keys.add(sessionKey(source));
    Object.assign(attachment.state, {
      phase: "error", error_code: "automatic_reconnect_timeout", message: "The connection timed out.",
    });

    render(<TerminalPage />);
    const source_tab = await screen.findByRole("tab", { name: /source/ });
    expect(source_tab.getAttribute("aria-selected")).toBe("false");
    const connection_count = attachment.connect.mock.calls.length;
    const recovery_count = attachment.reconnect.mock.calls.length;
    fireEvent.click(screen.getByRole("button", { name: "Notifications, 1 unread" }));
    const center = screen.getByRole("region", { name: "Notification center" });
    fireEvent.click(within(center).getByRole("button", { name: "Show pane" }));

    await waitFor(() => expect(source_tab.getAttribute("aria-selected")).toBe("true"));
    expect(attachment.selectExisting).toHaveBeenCalledWith(sessionKey(source));
    expect(attachment.connect).toHaveBeenCalledTimes(connection_count);
    expect(attachment.reconnect).toHaveBeenCalledTimes(recovery_count);
    expect(screen.queryByRole("region", { name: "Notification center" })).toBeNull();
  });

  it("uses the tab switcher shortcut to show a saved tab without starting a new connection", async () => {
    newTabWorkspace();
    render(<TerminalPage />);
    const switch_button = await screen.findByRole("button", { name: "Switch tab" });
    await waitFor(() => expect((switch_button as HTMLButtonElement).disabled).toBe(false));
    const connection_count = attachment.connect.mock.calls.length;
    const recovery_count = attachment.reconnect.mock.calls.length;

    shortcut("KeyO");
    const switcher = await screen.findByRole("dialog", { name: "Switch tab" });
    const query = within(switcher).getByRole("combobox", { name: "Find a tab" });
    fireEvent.change(query, { target: { value: "last" } });
    fireEvent.keyDown(query, { key: "Enter", code: "Enter" });

    const tab = screen.getByRole("tab", { name: /last/ });
    await waitFor(() => expect(document.activeElement).toBe(tab));
    expect(tab.getAttribute("aria-selected")).toBe("true");
    expect(attachment.connect).toHaveBeenCalledTimes(connection_count);
    expect(attachment.reconnect).toHaveBeenCalledTimes(recovery_count);
    expect(screen.queryByRole("dialog", { name: "Switch tab" })).toBeNull();
  });

  it("uses the visible pinned order for numbered native tab commands and follows moved tasks", async () => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    const { background_key } = sshTabsWithTask();
    const [first, second, third] = NUMBERED_TAB_COMMAND_IDS;
    render(<TerminalPage />);
    const task = await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    const saved = screen.getByRole("tab", { name: "remembered on test" });
    const background = screen.getByRole("tab", { name: "background on unused" });
    expect(screen.getAllByRole("tab")).toEqual([saved, task, background]);
    await waitFor(() => expect(api.syncCommandMenu).toHaveBeenLastCalledWith(expect.arrayContaining([
      expect.objectContaining({ command_id: first, enabled: true, keybinding: expect.objectContaining({ code: "Digit1", primary: true }) }),
    ]), expect.anything()));
    expect(api.syncCommandMenu.mock.lastCall?.[0]).not.toContainEqual(
      expect.objectContaining({ command_id: NUMBERED_TAB_COMMAND_IDS[8] }),
    );

    // AppKit owns Command-modified keys in the native macOS app.
    shortcut("Digit1", false);
    expect(screen.getByRole("tab", { selected: true })).toBe(task);
    nativeCommand(first);
    await waitFor(() => expect(document.activeElement).toBe(saved));
    expect(screen.getByRole("tab", { selected: true })).toBe(saved);
    expect(screen.getByRole("region", { name: "remembered" })).toBeTruthy();
    nativeCommand(third);
    expect(screen.getByRole("tab", { selected: true })).toBe(background);
    expect(attachment.selectExisting).toHaveBeenCalledWith(background_key);

    nativeCommand(second);
    await waitFor(() => expect(document.activeElement).toBe(task));
    expect(screen.getByRole("tab", { selected: true })).toBe(task);
    nativeCommand(COMMAND_IDS.moveTabRight);
    await waitFor(() => expect(screen.getAllByRole("tab")).toEqual([saved, background, task]));
    nativeCommand(second);
    expect(screen.getByRole("tab", { selected: true })).toBe(background);
    expect(attachment.selectExisting).toHaveBeenLastCalledWith(background_key);
    expectNoSshActivation();
  });

  it("returns from About to the selected tab by number and ignores an absent ninth tab", async () => {
    sshTabsWithTask();
    render(<TerminalPage />);
    const task = await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    nativeCommand(COMMAND_IDS.about);
    const about = await screen.findByRole("heading", { name: "About ctmux" });
    nativeCommand(NUMBERED_TAB_COMMAND_IDS[8]);
    expect(screen.getByRole("heading", { name: "About ctmux" })).toBe(about);
    expect(attachment.selectExisting).not.toHaveBeenCalled();
    nativeCommand(NUMBERED_TAB_COMMAND_IDS[1]);
    await waitFor(() => expect(document.activeElement).toBe(task));
    expect(screen.queryByRole("heading", { name: "About ctmux" })).toBeNull();
    expect(screen.getByRole("tab", { selected: true })).toBe(task);
    expectNoSshActivation();
  });

  it.each(["hidden", "visible"] as const)("defers workbench updates if the window becomes %s during render", async (visibility) => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
    sshTabsWithTask();
    const workspace = <TerminalPage />;
    const { rerender } = render(<>{workspace}</>);
    await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    fireEvent.keyDown(window, { key: "Meta", metaKey: true });
    const hints = () => document.querySelector(".terminal-tab-shortcut");
    expect(hints()).toBeTruthy();

    // Simulate a native visibility event while a sibling of the tabs renders.
    vi.spyOn(document, "visibilityState", "get").mockReturnValue(visibility);
    function ChangeVisibility() {
      document.dispatchEvent(new Event("visibilitychange"));
      return null;
    }
    const errors = vi.spyOn(console, "error");
    rerender(<>{workspace}<ChangeVisibility /></>);
    await waitFor(() => expect(hints()).toBeNull());
    expect(errors.mock.calls.flat().join(" ")).not.toContain("Cannot update a component");
    expectNoSshActivation();
  });

  it("defers native window focus updates that arrive during a render", async () => {
    sshTabsWithTask();
    const workspace = <TerminalPage />;
    const { rerender } = render(<>{workspace}</>);
    await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    function ChangeWindowFocus() {
      window.dispatchEvent(new Event("focus"));
      return null;
    }
    const errors = vi.spyOn(console, "error");
    await act(async () => { rerender(<>{workspace}<ChangeWindowFocus /></>); });
    expect(errors.mock.calls.flat().join(" ")).not.toContain("Cannot update a component");
  });

  it("shows the assigned position keys while the matching modifiers are held and clears them on blur", async () => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
    sshTabsWithTask();
    api.loadKeybindings.mockResolvedValue({
      path: "keybindings.json", revision: null, document: { schema_version: 1, overrides: [
        { command_id: NUMBERED_TAB_COMMAND_IDS[1], keybinding: null },
        { command_id: NUMBERED_TAB_COMMAND_IDS[2], keybinding: { primary: false, alt: true, code: "KeyG" } },
      ] },
    });
    render(<TerminalPage />);
    const task = await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    const saved = screen.getByRole("tab", { name: "remembered on test" });
    const background = screen.getByRole("tab", { name: "background on unused" });
    await waitFor(() => expect(saved.title).toContain("⌘1"));
    expect(saved.getAttribute("aria-keyshortcuts")).toContain("Meta+1");
    expect(task.title).not.toContain("⌘2");
    expect(background.title).toContain("⌥G");
    expect(background.getAttribute("aria-keyshortcuts")).toContain("Alt+G");
    const hints = () => [...document.querySelectorAll(".terminal-tab-shortcut")].map((node) => node.textContent);
    expect(hints()).toEqual([]);
    fireEvent.keyDown(window, { key: "Meta", metaKey: true });
    expect(hints()).toEqual(["1"]);
    fireEvent.keyUp(window, { key: "Meta" });
    expect(hints()).toEqual([]);
    fireEvent.keyDown(window, { key: "Alt", altKey: true });
    expect(hints()).toEqual(["G"]);
    await act(async () => { fireEvent.blur(window); });
    expect(hints()).toEqual([]);
    fireEvent.keyDown(window, { key: "Alt", altKey: true });
    await act(async () => {
      fireEvent(document, new Event("visibilitychange"));
      // The old release must not erase a new modifier press.
      fireEvent.keyDown(window, { key: "Meta", metaKey: true });
    });
    expect(hints()).toEqual(["1"]);
    await act(async () => { fireEvent(document, new Event("visibilitychange")); });
    expect(hints()).toEqual([]);
    expectNoSshActivation();
  });

  it.each([
    { platform: "MacIntel", shift: false },
    { platform: "Linux", shift: true },
  ])("limits numbered tab shortcuts to the workspace on $platform", async ({ platform, shift }) => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue(platform);
    sshTabsWithTask();
    render(<TerminalPage />);
    const task = await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    shortcut("Digit1", !shift);
    expect(screen.getByRole("tab", { selected: true })).toBe(task);
    const modifiers = { ctrlKey: platform === "Linux", metaKey: platform === "MacIntel", shiftKey: shift };
    expect(fireEvent.keyDown(task, { code: "Digit9", ...modifiers })).toBe(true);
    shortcut("KeyO");
    const query = await screen.findByRole("combobox", { name: "Find a tab" });
    fireEvent.keyDown(query, { code: "Digit1", ...modifiers });
    nativeCommand(NUMBERED_TAB_COMMAND_IDS[2]);
    expect(task.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(query);
    expect(attachment.selectExisting).not.toHaveBeenCalled();
    fireEvent.keyDown(query, { key: "Escape", code: "Escape" });
    expect(fireEvent.keyDown(task, { code: "Digit1", ...modifiers })).toBe(false);
    const saved = await screen.findByRole("tab", { name: "remembered on test", selected: true });
    await waitFor(() => expect(document.activeElement).toBe(saved));
    expectNoSshActivation();
  });

  it("jumps to unseen output in pinned order without reconnecting a saved SSH tab", async () => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("Linux");
    const { remembered, background_key } = sshTabsWithTask();
    api.loadKeybindings.mockResolvedValue({
      path: "keybindings.json", revision: null, document: { schema_version: 1, overrides: [
        { command_id: COMMAND_IDS.nextUnseenTab, keybinding: { primary: false, alt: true, code: "F2" } },
      ] },
    });
    render(<TerminalPage />);
    const task = await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    const button = screen.getByRole("button", { name: "Switch tab" });
    act(() => {
      attachment.on_live_output!(sessionKey(remembered));
      attachment.on_live_output!(background_key);
    });
    expect(screen.getByRole("tab", { selected: true })).toBe(task);
    expect(button.getAttribute("aria-description")).toBe("2 tabs with unseen output");
    fireEvent.keyDown(window, { code: "F2", altKey: true });
    await screen.findByRole("tab", { name: "background on unused", selected: true });
    expect(attachment.selectExisting).toHaveBeenCalledWith(background_key);
    expect(button.getAttribute("aria-description")).toBe("1 tab with unseen output");

    nativeCommand(COMMAND_IDS.nextUnseenTab);
    const saved = await screen.findByRole("tab", { name: "remembered on test", selected: true });
    await waitFor(() => expect(document.activeElement).toBe(saved));
    expect(button.hasAttribute("aria-description")).toBe(false);
    nativeCommand(COMMAND_IDS.nextUnseenTab);
    expect(screen.getByRole("tab", { selected: true })).toBe(saved);
    expectNoSshActivation();
  });

  it("toggles the last two visited tabs across a pinned SSH tab and a task without connecting", async () => {
    const { background_key } = sshTabsWithTask();
    render(<TerminalPage />);
    const task = await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    const saved = screen.getByRole("tab", { name: "remembered on test" });
    const background = screen.getByRole("tab", { name: "background on unused" });
    const selected = () => screen.getByRole("tab", { selected: true });
    shortcut("KeyB");
    expect(selected()).toBe(task);
    nativeCommand(NUMBERED_TAB_COMMAND_IDS[0]);
    await waitFor(() => expect(document.activeElement).toBe(saved));
    nativeCommand(NUMBERED_TAB_COMMAND_IDS[2]);
    expect(selected()).toBe(background);
    shortcut("KeyB");
    await waitFor(() => expect(document.activeElement).toBe(saved));
    expect(selected()).toBe(saved);
    nativeCommand(COMMAND_IDS.lastUsedTab);
    expect(selected()).toBe(background);
    expect(attachment.selectExisting).toHaveBeenLastCalledWith(background_key);
    nativeCommand(NUMBERED_TAB_COMMAND_IDS[1]);
    nativeCommand(COMMAND_IDS.lastUsedTab);
    expect(selected()).toBe(background);
    nativeCommand(COMMAND_IDS.lastUsedTab);
    await waitFor(() => expect(document.activeElement).toBe(task));
    expect(selected()).toBe(task);
    expectNoSshActivation();
  });

  it("skips the last visited tab while its archive is pending and after it closes", async () => {
    newTabWorkspace();
    let finish!: () => void;
    api.sessionCache.mockImplementationOnce(() => new Promise<void>((resolve) => { finish = resolve; }));
    render(<TerminalPage />);
    const source = await screen.findByRole("tab", { name: "source on local", selected: true });
    nativeCommand(NUMBERED_TAB_COMMAND_IDS[3]);
    nativeCommand(NUMBERED_TAB_COMMAND_IDS[0]);
    const first = screen.getByRole("tab", { name: "first on local", selected: true });
    fireEvent.click(screen.getByRole("button", { name: "Close last tab" }));
    await waitFor(() => expect(finish).toBeTypeOf("function"));
    nativeCommand(COMMAND_IDS.lastUsedTab);
    expect(screen.getByRole("tab", { selected: true })).toBe(source);
    await act(async () => finish());
    await waitFor(() => expect(screen.queryByRole("tab", { name: "last on local" })).toBeNull());
    nativeCommand(COMMAND_IDS.lastUsedTab);
    expect(screen.getByRole("tab", { selected: true })).toBe(first);
  });

  it("keeps later keyboard hints when the first tab is closing", async () => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
    sshTabsWithTask();
    let finish!: () => void;
    api.sessionCache.mockImplementationOnce(() => new Promise<void>((resolve) => { finish = resolve; }));
    render(<TerminalPage />);
    const first = await screen.findByRole("tab", { name: "remembered on test" });
    fireEvent.click(screen.getByRole("button", { name: "Close remembered tab" }));
    await waitFor(() => expect(finish).toBeTypeOf("function"));
    expect(first.getAttribute("aria-keyshortcuts")).toBeNull();
    fireEvent.keyDown(window, { key: "Meta", metaKey: true });
    const hints = () => [...document.querySelectorAll(".terminal-tab-shortcut")].map((node) => node.textContent);
    expect(hints()).toEqual(["2", "3"]);
    await act(async () => finish());
    await waitFor(() => expect(hints()).toEqual(["1", "2"]));
    fireEvent.keyUp(window, { key: "Meta" });
    expectNoSshActivation();
  });

  async function pendingMiddleTabClose() {
    const { saved, remembered, background_key } = sshTabsWithTask();
    saved.document.pinned_tabs = [];
    let finish!: (error?: Error) => void;
    api.sessionCache.mockImplementationOnce(() => new Promise<void>((resolve, reject) => {
      finish = (error) => error ? reject(error) : resolve();
    }));
    render(<TerminalPage />);
    const task = await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    const middle = screen.getByRole("tab", { name: "remembered on test" });
    const last = screen.getByRole("tab", { name: "background on unused" });
    expect(screen.getAllByRole("tab")).toEqual([task, middle, last]);
    act(() => {
      attachment.on_live_output!(sessionKey(remembered));
      attachment.on_live_output!(background_key);
    });
    fireEvent.click(screen.getByRole("button", { name: "Close remembered tab" }));
    await waitFor(() => expect(finish).toBeTypeOf("function"));
    expect(middle.getAttribute("aria-busy")).toBe("true");
    expect(middle.textContent).toContain("Closing…");
    expect(screen.getByText("Closing tab…").closest("button")?.getAttribute("aria-busy")).toBe("true");
    return { task, middle, last, finish };
  }

  it.each([COMMAND_IDS.nextTab, COMMAND_IDS.nextUnseenTab])("skips an archiving neighbor with %s and Previous Tab", async (next) => {
    const { task, last, finish } = await pendingMiddleTabClose();
    const selected = () => screen.getByRole("tab", { selected: true });
    nativeCommand(next);
    expect(selected()).toBe(last);
    nativeCommand(COMMAND_IDS.previousTab);
    expect(selected()).toBe(task);

    // Numbered shortcuts still refer to physical positions until the close commits.
    nativeCommand(NUMBERED_TAB_COMMAND_IDS[1]);
    expect(selected()).toBe(task);
    nativeCommand(NUMBERED_TAB_COMMAND_IDS[2]);
    expect(selected()).toBe(last);
    await act(async () => finish());
    await waitFor(() => expect(screen.getAllByRole("tab")).toEqual([task, last]));
    expect(selected()).toBe(last);
    expectNoSshActivation();
  });

  it("omits an archiving tab from the switcher and makes it selectable again if the archive fails", async () => {
    const { middle, finish } = await pendingMiddleTabClose();
    shortcut("KeyO");
    const switcher = within(await screen.findByRole("dialog", { name: "Switch tab" }));
    expect(switcher.getAllByRole("option")).toHaveLength(2);
    expect(switcher.queryByRole("option", { name: /remembered/ })).toBeNull();
    fireEvent.keyDown(switcher.getByRole("combobox"), { key: "Escape", code: "Escape" });

    await act(async () => finish(new Error("Local disk is full")));
    await screen.findByText("Could not close remembered");
    expect(middle.textContent).not.toContain("Closing…");
    expect(middle.closest(".terminal-tab")?.getAttribute("data-unseen-output")).toBe("true");
    shortcut("KeyO");
    const retry = within(await screen.findByRole("dialog", { name: "Switch tab" }));
    fireEvent.click(retry.getByRole("option", { name: /remembered/ }));
    await waitFor(() => expect(document.activeElement).toBe(middle));
    expect(screen.getByRole("tab", { selected: true })).toBe(middle);
    expectNoSshActivation();
    fireEvent.click(screen.getByRole("button", { name: "Close remembered tab" }));
    await waitFor(() => expect(screen.queryByRole("tab", { name: "remembered on test" })).toBeNull());
    expect(api.sessionCache).toHaveBeenCalledTimes(2);
    expectNoSshActivation();
  });

  it("browses saved SSH tabs with Previous Tab and Next Tab until Connect host is requested", async () => {
    const { remembered, background_key } = sshTabsWithTask();
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "Saved task on Local", selected: true });

    nativeCommand(COMMAND_IDS.previousTab);
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    expectNoSshActivation();
    nativeCommand(COMMAND_IDS.nextTab);
    await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    nativeCommand(COMMAND_IDS.nextTab);
    await screen.findByRole("tab", { name: "background on unused", selected: true });
    expect(attachment.selectExisting).toHaveBeenCalledWith(background_key);
    nativeCommand(COMMAND_IDS.nextTab);
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    expectNoSshActivation();

    api.inspectKnownSessions.mockResolvedValueOnce([{
      session_id: remembered.session_id, session: { ...remembered, status: "running" }, shell_state: null, error: null,
    }]);
    fireEvent.click(screen.getByRole("button", { name: "Connect host" }));
    await waitFor(() => expect(attachment.connect).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ session_id: "known-id", target: expect.objectContaining({ host_id: "test-id" }) }),
      expect.objectContaining({ exact_session_id: true }),
    ));
    expect(api.probeSshHost).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ host_id: "test-id" }), expect.any(String), expect.any(Function),
    );
  });

  it("closes a background tab menu before returning to the live pane without selecting its owner", async () => {
    const user = userEvent.setup();
    newTabWorkspace();
    render(<TerminalPage />);
    const selected = await screen.findByRole("tab", { name: "source on local", selected: true });
    const background = screen.getByRole("tab", { name: "Saved task on Local" });
    const pane = screen.getByText("Terminal renderer").closest(".view-pane");
    const connections = attachment.connect.mock.calls.length;
    background.focus();
    await user.keyboard("{Shift>}{F10}{/Shift}");
    expect(screen.getByRole("menu")).toBeTruthy();
    await user.keyboard("{Escape}");
    expect(document.activeElement).toBe(background);
    await user.keyboard("{Escape}");
    await waitFor(() => expect(document.activeElement).toBe(pane));
    expect(screen.getByRole("tab", { selected: true })).toBe(selected);
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
    expect(attachment.detach).not.toHaveBeenCalled();
    expect(attachment.handleInput).not.toHaveBeenCalled();
  });

  it("keeps focus on the tab strip while browsing SSH sessions and tasks with arrows, Home and End", async () => {
    const { background_key } = sshTabsWithTask();
    const user = userEvent.setup();
    render(<TerminalPage />);
    const task = await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    const saved = screen.getByRole("tab", { name: "remembered on test" });
    const background = screen.getByRole("tab", { name: "background on unused" });
    expect(background.getAttribute("data-attachment-status")).toBe("live");
    task.focus();
    for (const [key, expected] of [
      ["ArrowLeft", saved],
      ["End", background],
      ["ArrowRight", saved],
      ["ArrowRight", task],
      ["Home", saved],
    ] as const) {
      await user.keyboard(`{${key}}`);
      expect(screen.getByRole("tab", { selected: true })).toBe(expected);
      expect(document.activeElement).toBe(expected);
      expectNoSshActivation();
    }
    expect(attachment.selectExisting).toHaveBeenCalledWith(background_key);
    expect(screen.getByRole("button", { name: "Connect host" })).toBeTruthy();
    expect(fireEvent.keyDown(saved, { key: "Escape" })).toBe(true);
    expect(document.activeElement).toBe(saved);
    expectNoSshActivation();
  });

  it.each([
    { kind: "new", control: "task tab" },
    { kind: "existing", control: "task tab" },
    { kind: "new", control: "Commands" },
  ])("keeps focus on $control after delayed lookup of an interactive task ($kind attachment)", async ({ kind, control }) => {
    const { task_session } = interactiveTaskWorkspace();
    const key = sessionKey(task_session);
    if (kind === "existing") attachment.session_keys.add(key);
    const user = userEvent.setup();
    render(<TerminalPage />);
    const build = await screen.findByRole("tab", { name: "Build on Local" });
    let finish!: () => void;
    api.inspectKnownSessions.mockImplementationOnce(() => new Promise((resolve) => {
      finish = () => resolve([{ session_id: task_session.session_id, session: task_session, shell_state: null, error: null }]);
    }));
    screen.getByRole("tab", { name: "source on local", selected: true }).focus();
    await user.keyboard("{ArrowRight}");
    await waitFor(() => expect(api.inspectKnownSessions).toHaveBeenCalledWith({ kind: "local" }, [task_session.session_id]));
    expect(document.activeElement).toBe(build);
    expect(build.getAttribute("aria-selected")).toBe("true");
    expect(attachment.connect).not.toHaveBeenCalled();

    const focused = control === "Commands" ? screen.getByRole("button", { name: "Commands" }) : build;
    if (focused !== build) focused.focus();
    await act(async () => finish());
    if (kind === "existing") {
      expect(attachment.selectExisting).toHaveBeenCalledWith(key);
      expect(attachment.connect).not.toHaveBeenCalled();
    } else {
      expect(attachment.connect).toHaveBeenCalledExactlyOnceWith(
        task_session, expect.objectContaining({ focus_on_connect: false }),
      );
    }
    expect(attachment.reconnect).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(focused);
  });

  it.each(["tab click", "Enter", "sidebar click"])("opens the exact saved SSH session on explicit activation by %s", async (action) => {
    sshTabsWithTask();
    const user = userEvent.setup();
    render(<TerminalPage />);
    const saved = await screen.findByRole("tab", { name: "remembered on test" });
    if (action === "tab click") {
      await user.click(saved);
    } else if (action === "sidebar click") {
      await user.click(screen.getByRole("button", { name: "~/work — remembered" }));
    } else {
      screen.getByRole("tab", { selected: true }).focus();
      await user.keyboard("{ArrowLeft}");
      expectNoSshActivation();
      await user.keyboard("{Enter}");
    }
    expect(saved.getAttribute("aria-selected")).toBe("true");
    expect(attachment.connect).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ session_id: "known-id", target: expect.objectContaining({ host_id: "test-id" }) }),
      expect.objectContaining({ exact_session_id: true }),
    );
  });

  it("renames a saved session without opening a tab or changing the active session with the same ID on another host", async () => {
    const { source, saved } = newTabWorkspace();
    const target = { kind: "ssh" as const, destination: "test", host_id: "test-id", host_name: "test", method_id: "default" };
    saved.document.sessions.push({
      ...saved.document.sessions[1], host_id: target.host_id,
      last_known_cwd: "/remote/Build files", last_known_cwd_display: "~/Build files",
    });
    api.renameSession.mockResolvedValueOnce({ ...source, target, name: "build-log" });
    render(<TerminalPage />);
    const active = await screen.findByRole("tab", { name: "source on local", selected: true });
    const tabs = screen.getAllByRole("tab");
    const connect_count = attachment.connect.mock.calls.length;
    const inspections = api.inspectKnownSessions.mock.calls.length;
    const group = within(screen.getByRole("region", { name: "test sessions" }));
    const trigger = group.getByRole("button", { name: "Session actions for source" });
    fireEvent.click(trigger);
    fireEvent.click(screen.getByRole("menuitem", { name: "Rename session…" }));
    const dialog = screen.getByRole("dialog", { name: "Rename Session", description: /test.*Last known folder.*~\/Build files/ });
    expect(dialog.textContent).toContain("~/Build files");
    expect(dialog.outerHTML).not.toContain("/remote/Build files");
    expect(dialog.textContent).not.toContain("/source");
    expect(api.inspectKnownSessions).toHaveBeenCalledTimes(inspections);
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.renameSession).not.toHaveBeenCalled();
    const input = within(dialog).getByRole("textbox", { name: "Session name" });
    expect(input).toHaveProperty("value", source.name);
    expect(input).toHaveProperty("selectionStart", 0);
    expect(input).toHaveProperty("selectionEnd", source.name.length);
    fireEvent.change(input, { target: { value: "build-log" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Rename" }));

    await waitFor(() => expect(document.activeElement).toBe(trigger));
    expect(group.getByRole("button", { name: "Session actions for build-log" })).toBe(trigger);
    expect(api.renameSession).toHaveBeenCalledExactlyOnceWith({ target, session_id: source.session_id, name: "build-log" });
    expect(screen.getByRole("tab", { name: "source on local", selected: true })).toBe(active);
    expect(screen.getAllByRole("tab")).toEqual(tabs);
    expect(attachment.connect).toHaveBeenCalledTimes(connect_count);
    expect(attachment.detach).not.toHaveBeenCalled();
    await waitFor(() => expect(api.updateWorkspace).toHaveBeenLastCalledWith(expect.anything(), expect.objectContaining({
      sessions: expect.arrayContaining([
        expect.objectContaining({ host_id: "local", session_id: source.session_id, name: source.name }),
        expect.objectContaining({ host_id: target.host_id, session_id: source.session_id, name: "build-log" }),
      ]),
      active_tab: saved.document.active_tab,
    })));
  });

  const rename_bindings = {
    F2: null,
    "configured F2": { primary: false, code: "F2" },
    "configured Alt+R": { primary: false, code: "KeyR", alt: true },
  };

  async function pressRemoteRenameShortcut(origin: string, binding: keyof typeof rename_bindings, paused = false) {
    const { saved, source } = newTabWorkspace();
    const remote = { kind: "session", host_id: "test-id", session_id: source.session_id } as const;
    saved.document.sessions.push({ ...saved.document.sessions[1], host_id: remote.host_id });
    const sidebar = origin.startsWith("sidebar");
    if (!sidebar) saved.document.tabs.push(remote);
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: paused });
    const keybinding = rename_bindings[binding];
    if (keybinding) api.loadKeybindings.mockResolvedValue({
      path: "keybindings.json", revision: null, document: { schema_version: 1, overrides: [
        { command_id: COMMAND_IDS.renameSession, keybinding },
      ] },
    });
    render(<TerminalPage />);
    const active = await screen.findByRole("tab", { name: "source on local", selected: true });
    if (paused) await screen.findByRole("status", { name: "Host connection for test: Disconnected manually" });
    const shortcut = keybinding ? formatKeybinding(keybinding, detectShortcutPlatform()) : "F2";
    if (keybinding) {
      await waitFor(() => expect(api.syncCommandMenu).toHaveBeenLastCalledWith(expect.arrayContaining([
        expect.objectContaining({ command_id: COMMAND_IDS.renameSession, title: expect.stringContaining(shortcut) }),
      ]), expect.anything()));
    }
    const tabs = screen.getAllByRole("tab");
    const connections = attachment.connect.mock.calls.length;
    const inspections = api.inspectKnownSessions.mock.calls.length;
    const trigger = sidebar
      ? within(screen.getByRole("region", { name: "test sessions" })).getByRole("button", { name: /— source$/ })
      : screen.getByRole("tab", { name: "source on test", selected: false });
    trigger.focus();
    if (origin.endsWith("menu")) {
      fireEvent.keyDown(trigger, { key: "F10", code: "F10", shiftKey: true });
      expect(screen.getByRole("menu").contains(document.activeElement)).toBe(true);
      const rename = screen.getByRole("menuitem", { name: "Rename session…" });
      expect(rename).toHaveProperty("disabled", paused);
      expect(rename.getAttribute("aria-keyshortcuts")).toBe(paused ? null : keybinding?.code === "KeyR" ? "Alt+R" : "F2");
      expect(rename.querySelector("kbd")?.textContent).toBe(paused ? undefined : shortcut);
    }
    fireEvent.keyDown(document.activeElement!, keybinding?.code === "KeyR"
      ? { key: "r", code: "KeyR", altKey: true }
      : { key: "F2", code: "F2" });
    return { active, source, tabs, connections, inspections, trigger };
  }

  it.each([
    { binding: "F2", origin: "sidebar" },
    { binding: "F2", origin: "background tab" },
    { binding: "configured F2", origin: "sidebar" },
    { binding: "configured F2", origin: "background tab" },
    { binding: "configured F2", origin: "background tab menu" },
    { binding: "configured Alt+R", origin: "sidebar menu" },
    { binding: "configured Alt+R", origin: "background tab" },
  ] as const)("$binding targets the focused $origin without activating its same-ID remote session", async ({ origin, binding }) => {
    const { active, source, tabs, connections, inspections, trigger } = await pressRemoteRenameShortcut(origin, binding);
    const dialog = screen.getByRole("dialog", { name: "Rename Session", description: /test/ });
    const input = within(dialog).getByRole("textbox", { name: "Session name" });
    expect(document.activeElement).toBe(input);
    expect(input).toMatchObject({ value: source.name, selectionStart: 0, selectionEnd: source.name.length });
    fireEvent.keyDown(input, { key: "Escape", code: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(trigger));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getAllByRole("tab")).toEqual(tabs);
    expect(screen.getByRole("tab", { selected: true })).toBe(active);
    expect(api.renameSession).not.toHaveBeenCalled();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).toHaveBeenCalledTimes(inspections);
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it.each([
    { binding: "configured F2", origin: "sidebar" },
    { binding: "configured Alt+R", origin: "background tab menu" },
  ] as const)("$binding never renames the active session from a disconnected $origin", async ({ origin, binding }) => {
    const { active, connections, inspections } = await pressRemoteRenameShortcut(origin, binding, true);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByRole("tab", { selected: true })).toBe(active);
    expect(api.renameSession).not.toHaveBeenCalled();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).toHaveBeenCalledTimes(inspections);
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it("honors a configured F2 command while a session tab has focus", async () => {
    newTabWorkspace();
    api.loadKeybindings.mockResolvedValue({
      path: "keybindings.json", revision: null, document: { schema_version: 1, overrides: [
        { command_id: COMMAND_IDS.sessionDetails, keybinding: { primary: false, code: "F2" } },
      ] },
    });
    render(<TerminalPage />);
    const tab = await screen.findByRole("tab", { name: "source on local", selected: true });
    await waitFor(() => expect(screen.getByRole("button", { name: "Session details" }).title).toContain("F2"));
    fireEvent.contextMenu(tab);
    const rename = screen.getByRole("menuitem", { name: "Rename session…" });
    expect(rename.hasAttribute("aria-keyshortcuts")).toBe(false);
    expect(rename.querySelector("kbd")).toBeNull();
    fireEvent.keyDown(rename, { key: "Escape" });
    tab.focus();
    fireEvent.keyDown(tab, { key: "F2", code: "F2" });
    expect(screen.getByRole("group", { name: "Session details" })).toBe(document.activeElement);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(api.renameSession).not.toHaveBeenCalled();
  });

  it.each(["tab", "sidebar", "start screen"])(
    "shows a manually disconnected SSH session offline when selected from the %s",
    async (origin) => {
      api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: true });
      if (origin === "tab") {
        sshTabsWithTask();
      } else {
        const saved = snapshot();
        saved.document.tabs = [];
        saved.document.active_tab = null;
        api.loadWorkspace.mockResolvedValue(saved);
      }
      render(<TerminalPage />);
      await screen.findByRole("status", { name: "Host connection for test: Disconnected manually" });
      const entry = origin === "tab" ? screen.getByRole("tab", { name: "remembered on test", selected: false })
        : origin === "sidebar" ? screen.getByRole("button", { name: "~/work — remembered" })
        : within(screen.getByRole("list", { name: "Remembered sessions" })).getByRole("button", { name: /remembered.*test/i });
      fireEvent.click(entry);

      const saved = await screen.findByRole("region", { name: "remembered" });
      expect(within(saved).getByText("~/work")).toBeTruthy();
      expect(within(saved).getByText("Disconnected manually")).toBeTruthy();
      expect(within(saved).getByRole("button", { name: "Connect host" })).toHaveProperty("disabled", false);
      const tab = screen.getByRole("tab", { name: "remembered on test", selected: true });
      await waitFor(() => expect(document.activeElement).toBe(tab));
      expect(api.updateWorkspace.mock.lastCall?.[1].active_tab).toMatchObject({ host_id: "test-id", session_id: "known-id" });
      const writes = api.updateWorkspace.mock.calls.length;
      fireEvent.click(tab);
      expect(api.updateWorkspace).toHaveBeenCalledTimes(writes);
      expectNoSshActivation();
      expect(api.listSessions).not.toHaveBeenCalled();
      expect(api.configurePortForward).not.toHaveBeenCalled();
    },
  );

  it("disables rename and termination on a manually disconnected host", async () => {
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: true });
    render(<TerminalPage />);
    await screen.findByRole("status", { name: "Host connection for test: Disconnected manually" });
    await waitFor(() => expect(api.syncCommandMenu).toHaveBeenLastCalledWith(expect.arrayContaining([
      expect.objectContaining({ command_id: COMMAND_IDS.close, enabled: false }),
    ]), expect.anything()));
    nativeCommand(COMMAND_IDS.close);
    expect(screen.queryByRole("dialog")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Session actions for remembered" }));
    for (const name of ["Rename session…", "Terminate session…"]) {
      const action = screen.getByRole("menuitem", { name });
      expect(action).toHaveProperty("disabled", true);
      expect(action.getAttribute("aria-description")).toBe("Connect host first");
    }
    expect(api.renameSession).not.toHaveBeenCalled();
    expect(api.killSession).not.toHaveBeenCalled();
    expect(api.sessionCache).not.toHaveBeenCalled();
    expectNoSshActivation();
  });

  it("archives only local history when removing a session from a manually disconnected host", async () => {
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: true });
    render(<TerminalPage />);
    await screen.findByRole("status", { name: "Host connection for test: Disconnected manually" });
    chooseSessionAction("remembered", "Remove from workspace…");
    const dialog = screen.getByRole("dialog", { name: "Remove from workspace" });
    expect(api.sessionCache).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "Remove from workspace" }));
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      sessions: [], tabs: [], active_tab: null,
    }));
    expect(api.sessionCache).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      kind: "archive", mode: "finish", host_key: "host:test-id", session_id: "known-id",
    }));
    expect(api.sessionCache.mock.calls[0][0].target).toBeUndefined();
    expect(api.killSession).not.toHaveBeenCalled();
    expect(api.listSessions).not.toHaveBeenCalled();
    expectNoSshActivation();
  });

  it("keeps the confirmed session name when an earlier refresh finishes after the rename", async () => {
    const { source } = newTabWorkspace();
    api.renameSession.mockResolvedValueOnce({ ...source, name: "release-check" });
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "source on local" });
    await waitFor(() => expect(api.syncCommandMenu).toHaveBeenLastCalledWith(expect.arrayContaining([
      expect.objectContaining({ command_id: COMMAND_IDS.renameSession, enabled: true }),
    ]), expect.anything()));
    const connect_count = attachment.connect.mock.calls.length;
    let finish_refresh!: () => void;
    api.inspectKnownSessions.mockImplementationOnce(() => new Promise((resolve) => {
      finish_refresh = () => resolve([{ session_id: source.session_id, session: source, shell_state: null, error: null }]);
    }));
    nativeCommand(COMMAND_IDS.refreshSessions);
    await waitFor(() => expect(finish_refresh).toBeTypeOf("function"));

    nativeCommand(COMMAND_IDS.renameSession);
    const dialog = await screen.findByRole("dialog", { name: "Rename Session" });
    const input = within(dialog).getByRole("textbox", { name: "Session name" });
    expect(input).toHaveProperty("value", source.name);
    fireEvent.change(input, { target: { value: "release-check" } });
    fireEvent.click(within(dialog).getByRole("button", { name: /^Rename$/ }));
    await screen.findByRole("tab", { name: "release-check on local" });
    await act(async () => finish_refresh());

    expect(screen.getByRole("tab", { name: "release-check on local" })).toHaveProperty("ariaSelected", "true");
    expect(screen.queryByRole("tab", { name: "source on local" })).toBeNull();
    expect(api.renameSession).toHaveBeenCalledExactlyOnceWith({
      target: { kind: "local" }, session_id: source.session_id, name: "release-check",
    });
    expect(attachment.connect).toHaveBeenCalledTimes(connect_count);
    expect(attachment.detach).not.toHaveBeenCalled();
    await waitFor(() => expect(api.updateWorkspace).toHaveBeenLastCalledWith(expect.anything(), expect.objectContaining({
      sessions: expect.arrayContaining([expect.objectContaining({ session_id: source.session_id, name: "release-check" })]),
      active_tab: { kind: "session", host_id: "local", session_id: source.session_id },
    })));
  });

  it("saves a remapped shortcut through quick input, updates labels, and restores it on restart", async () => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("Linux");
    const first = render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    shortcut("KeyP");
    fireEvent.change(
      screen.getByRole("combobox", { name: "Search commands" }),
      { target: { value: "Configure Keyboard Shortcuts" } },
    );
    fireEvent.click(
      screen.getByRole("option", { name: /Configure Keyboard Shortcuts/ }),
    );
    fireEvent.click(screen.getByRole("option", { name: /^New Shell/ }));
    fireEvent.change(screen.getByRole("textbox", { name: "Shortcut" }), {
      target: { value: "Primary+Shift+Y" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save shortcut" }));
    const picker = await screen.findByRole("dialog", {
      name: "Keyboard shortcuts",
    });
    expect(
      screen.getByRole("option", { name: /New Shell/ }).textContent,
    ).toContain("Ctrl+Shift+Y");
    expect(api.saveKeybindings).toHaveBeenCalledExactlyOnceWith(null, {
      schema_version: 1,
      overrides: [
        {
          command_id: COMMAND_IDS.newShell,
          keybinding: { code: "KeyY", primary: true, shift: true, alt: false },
        },
      ],
    });
    fireEvent.keyDown(picker, { key: "Escape" });
    shortcut("KeyN");
    expect(screen.queryByRole("dialog")).toBeNull();
    shortcut("KeyY");
    expect(
      screen.getByRole("dialog", { name: "New shell — Choose a host" }),
    ).toBeTruthy();
    first.unmount();
    const document = api.saveKeybindings.mock.calls[0][1];
    api.loadKeybindings.mockResolvedValue({
      path: "/test/keybindings.json",
      revision: JSON.stringify(document),
      document,
    });
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    shortcut("KeyN");
    expect(screen.queryByRole("dialog")).toBeNull();
    shortcut("KeyY");
    expect(
      screen.getByRole("dialog", { name: "New shell — Choose a host" }),
    ).toBeTruthy();
  });

  it("uses the remapped close shortcut for both requesting and confirming, and supports unbinding", async () => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("Linux");
    api.loadKeybindings.mockResolvedValue({
      path: "/test/keybindings.json",
      revision: "one",
      document: {
        schema_version: 1,
        overrides: [
          {
            command_id: COMMAND_IDS.close,
            keybinding: { code: "KeyY", primary: true, shift: true },
          },
          { command_id: COMMAND_IDS.newShell, keybinding: null },
        ],
      },
    });
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    shortcut("KeyN");
    shortcut("KeyE");
    expect(screen.queryByRole("dialog")).toBeNull();
    shortcut("KeyY");
    expect(screen.getByRole("dialog").textContent).toContain(
      "Press Ctrl+Shift+Y to confirm",
    );
    expect(api.killSession).not.toHaveBeenCalled();
    shortcut("KeyY");
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: "Session actions for remembered" }),
      ).toBeNull(),
    );
    expect(api.killSession).toHaveBeenCalledOnce();
  });

  it("dispatches configured dialog accept/cancel keys without exposing app commands", async () => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("Linux");
    api.loadKeybindings.mockResolvedValue({
      path: "/test/keybindings.json",
      revision: "one",
      document: {
        schema_version: 1,
        overrides: [
          {
            command_id: "quick_input.cancel",
            keybinding: { code: "Escape", primary: false, alt: true },
          },
          {
            command_id: "quick_input.accept",
            keybinding: { code: "Enter", primary: true },
          },
        ],
      },
    });
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    shortcut("KeyN");
    const picker = screen.getByRole("dialog");
    fireEvent.keyDown(picker, { key: "Escape" });
    expect(screen.getByRole("dialog")).toBe(picker);
    fireEvent.keyDown(picker, { code: "Enter", ctrlKey: true });
    const input = screen.getByRole("textbox", { name: "Working directory" });
    fireEvent.change(input, { target: { value: "/chosen/path" } });
    nativeCommand(COMMAND_IDS.close);
    expect(api.killSession).not.toHaveBeenCalled();
    api.createSession.mockResolvedValue(newSession());
    fireEvent.keyDown(input, { code: "Enter", ctrlKey: true });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(api.createSession.mock.calls[0][0].working_directory).toBe(
      "/chosen/path",
    );
    shortcut("KeyN");
    fireEvent.keyDown(screen.getByRole("dialog"), {
      key: "Escape",
      altKey: true,
    });
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("preserves bindings and the editor draft when saving fails", async () => {
    api.saveKeybindings.mockRejectedValue(new Error("changed on disk"));
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    nativeCommand(COMMAND_IDS.configureKeybindings);
    fireEvent.click(screen.getByRole("option", { name: /^New Shell/ }));
    fireEvent.change(screen.getByRole("textbox", { name: "Shortcut" }), {
      target: { value: "Alt+F2" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save shortcut" }));
    await screen.findByText("changed on disk");
    expect(
      (screen.getByRole("textbox", { name: "Shortcut" }) as HTMLInputElement)
        .value,
    ).toBe("Alt+F2");
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    shortcut("KeyN");
    expect(
      screen.getByRole("dialog", { name: "New shell — Choose a host" }),
    ).toBeTruthy();
  });

  it("keeps defaults usable when loading shortcut settings fails, without overwriting the file", async () => {
    api.loadKeybindings.mockRejectedValue(
      new Error("invalid keybindings.json"),
    );
    render(<TerminalPage />);
    await screen.findByText(/Keyboard shortcuts: invalid keybindings.json/);
    shortcut("KeyN");
    expect(
      screen.getByRole("dialog", { name: "New shell — Choose a host" }),
    ).toBeTruthy();
    expect(api.saveKeybindings).not.toHaveBeenCalled();
  });

  it("opens close confirmation with native Cmd+E, then confirms once with Cmd+E", async () => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
    let finishArchive!: () => void;
    api.sessionCache.mockImplementation((action) => action.kind === "archive" && action.mode === "before_terminate"
      ? new Promise((resolve) => { finishArchive = () => resolve({ kind: "archived", daemon_snapshot: true }); })
      : Promise.resolve({ kind: "archived" }));
    let finishKill!: () => void;
    api.killSession.mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          finishKill = resolve;
        }),
    );
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    // Queued events before the dialog renders must only open confirmation.
    nativeCommand(COMMAND_IDS.close, 2);
    const dialog = screen.getByRole("dialog", { name: "Terminate session" });
    expect(dialog.textContent).toContain("Press ⌘E to confirm");
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "Cancel" }),
    );
    expect(api.killSession).not.toHaveBeenCalled();
    nativeCommand(COMMAND_IDS.disconnect);
    shortcut("KeyN");
    shortcut("KeyP");
    expect(screen.getAllByRole("dialog")).toEqual([dialog]);
    expect(attachment.detach).not.toHaveBeenCalled();
    // Confirmation is consumed synchronously, even before React rerenders.
    nativeCommand(COMMAND_IDS.close, 2);
    nativeCommand(COMMAND_IDS.close);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(api.killSession).not.toHaveBeenCalled();
    expect(api.sessionCache).toHaveBeenCalledWith(expect.objectContaining({ kind: "archive", mode: "before_terminate", session_id: "known-id" }));
    await act(async () => finishArchive());
    expect(api.killSession).toHaveBeenCalledExactlyOnceWith({
      target: { kind: "ssh", destination: "test", host_id: "test-id", host_name: "test", method_id: "default" },
      session_id: "known-id",
    });
    await act(async () => finishKill());
    expect(api.sessionCache).toHaveBeenCalledWith(expect.objectContaining({ kind: "archive", mode: "use_saved", session_id: "known-id" }));
  });

  it.each([
    { phase: "ended", error_code: null, message: "Session exited" },
    { phase: "error", error_code: "session_not_found", message: "Session no longer exists" },
    { phase: "disconnected", error_code: "session_not_found", message: "Session missing after disconnect" },
  ])("blocks a pending termination and keeps local cleanup available after $message", async (observation) => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("Linux");
    const session = restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0];
    const { rerender } = render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    shortcut("KeyE");
    const dialog = screen.getByRole("dialog", { name: "Terminate session" });
    const confirm = within(dialog).getByRole("button", { name: "Terminate session" });
    expect(confirm.hasAttribute("disabled")).toBe(false);

    Object.assign(attachment.state, { session, ...observation });
    rerender(<TerminalPage />);
    await waitFor(() => expect(confirm.hasAttribute("disabled")).toBe(true));
    expect(dialog.textContent).not.toContain("Press Ctrl+Shift+E to confirm");
    fireEvent.click(confirm);
    shortcut("KeyE");
    nativeCommand(COMMAND_IDS.close);
    expect(screen.getByRole("dialog")).toBe(dialog);
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    shortcut("KeyE");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(api.sessionCache).not.toHaveBeenCalledWith(expect.objectContaining({ mode: "before_terminate" }));

    const name = "Session actions for remembered";
    const trigger = screen.getByRole("button", { name });
    fireEvent.click(trigger);
    const menu = within(screen.getByRole("menu", { name }));
    expect(menu.queryByRole("menuitem", { name: "Terminate session…" })).toBeNull();
    expect(menu.queryByRole("menuitem", { name: "Rename session…" })).toBeNull();
    expect(menu.getByRole("menuitem", { name: "Close tab" }).hasAttribute("disabled")).toBe(false);
    const remove = menu.getByRole("menuitem", { name: "Remove from workspace…" });
    expect(remove.textContent).not.toContain("Keeps running");
    fireEvent.click(remove);
    const removal = screen.getByRole("dialog", { name: "Remove from workspace" });
    expect(removal.textContent).toContain("closes the tab and removes the saved entry");
    expect(removal.textContent).not.toContain("keep running");
    fireEvent.click(within(removal).getByRole("button", { name: "Remove from workspace" }));
    await waitFor(() => expect(trigger.isConnected).toBe(false));
    expect(api.killSession).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  it("confirms only the non-active session named by the sidebar close dialog", async () => {
    const saved = snapshot();
    saved.document.sessions.push({
      host_id: "test-id",
      session_id: "other-id",
      name: "other",
      last_known_cwd: null,
      last_known_cwd_display: null,
    });
    api.loadWorkspace.mockResolvedValue(saved);
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    chooseSessionAction("other", "Terminate session…");
    const dialog = screen.getByRole("dialog", {
      name: "Terminate session", description: /other.*test.*stops all panes.*everyone/i,
    });
    expect(dialog.textContent).not.toContain("~/work");
    expect(document.activeElement).toBe(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(api.killSession).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
    nativeCommand(COMMAND_IDS.close);
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "Session actions for other" })).toBeNull(),
    );
    expect(api.killSession).toHaveBeenCalledExactlyOnceWith({
      target: { kind: "ssh", destination: "test", host_id: "test-id", host_name: "test", method_id: "default" },
      session_id: "other-id",
    });
    expect(api.sessionCache).toHaveBeenCalledWith(expect.objectContaining({ kind: "archive", session_id: "other-id", reason: "Session terminated" }));
    expect(
      screen.getByRole("button", { name: "Session actions for remembered" }),
    ).toBeTruthy();
  });

  it.each(["Remove from workspace", "Terminate session"])("shows all panes in the chosen session before %s, including zoomed splits", async (title) => {
    const user = userEvent.setup();
    const saved = snapshot();
    saved.document.sessions.push({ ...saved.document.sessions[0], host_id: "unused-id" });
    api.loadWorkspace.mockResolvedValue(saved);
    render(<TerminalPage />);
    const group = await screen.findByRole("region", { name: "unused sessions" });
    const trigger = within(group).getByRole("button", { name: "Session actions for remembered" });
    const sessions = restoreWorkspace(saved.document, hostSnapshot().document).sessions;
    const session = sessions.find((item) => item.target.kind === "ssh" && item.target.host_id === "unused-id")!;
    const leaf = (terminal_id: string) => ({ kind: "terminal", terminal_id } as const);
    act(() => publishSessionView({
      session, attachment_id: "preview",
      view: {
        session_id: session.session_id, session_name: session.name, view_id: "split", revision: "2",
        canvas_size: session.terminal_size, zoomed_terminal_id: "left", panes: [], terminals: [],
        layout: { kind: "split", axis: "horizontal", children: [
          leaf("left"), { kind: "split", axis: "vertical", children: [leaf("top"), leaf("bottom")] },
        ] },
      },
    }));
    await user.click(trigger);
    await user.click(screen.getByRole("menuitem", { name: title + "…" }));
    const dialog = screen.getByRole("dialog", { name: title, description: /remembered.*unused.*Last seen with 3 panes/ });
    expect(document.activeElement).toBe(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(dialog.textContent).toContain(title === "Terminate session" ? "stops all panes" : "processes will continue");
    await user.keyboard("{Enter}");
    expectNoSshActivation();
    expect(api.killSession).not.toHaveBeenCalled();
    await waitFor(() => expect(document.activeElement).toBe(trigger));
    const other = within(screen.getByRole("region", { name: "test sessions" }));
    await user.click(other.getByRole("button", { name: "Session actions for remembered" }));
    await user.click(screen.getByRole("menuitem", { name: title + "…" }));
    expect(screen.getByRole("dialog", { name: title }).textContent).not.toContain("Last seen with");
    await user.keyboard("{Escape}");
    expectNoSshActivation();
    expect(api.killSession).not.toHaveBeenCalled();
  });

  it.each(["Remove from workspace", "Terminate session"])("identifies the host for %s even with identical names and IDs", async (title) => {
    const saved = snapshot();
    saved.document.sessions.push({
      ...saved.document.sessions[0], host_id: "unused-id",
      last_known_cwd: "/remote/Build files", last_known_cwd_display: "~/Build files",
    });
    api.loadWorkspace.mockResolvedValue(saved);
    render(<TerminalPage />);
    const group = await screen.findByRole("region", { name: "unused sessions" });
    const trigger = within(group).getByRole("button", { name: "Session actions for remembered" });
    fireEvent.click(trigger);
    fireEvent.click(screen.getByRole("menuitem", { name: title + "…" }));
    const dialog = screen.getByRole("dialog", { name: title, description: /remembered.*unused.*Last known folder.*~\/Build files/ });
    expect(dialog.textContent).toContain("~/Build files");
    expect(dialog.outerHTML).not.toContain("/remote/Build files");
    expect(dialog.textContent).not.toContain("~/work");
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
    expect(api.killSession).not.toHaveBeenCalled();
    expect(api.sessionCache).not.toHaveBeenCalled();
    if (title === "Remove from workspace") {
      expect(dialog.textContent).toContain("processes will continue");
      expect(dialog.textContent).not.toContain("closes the tab");
    }
    fireEvent.click(within(dialog).getByRole("button", { name: title }));
    await waitFor(() => expect(trigger.isConnected).toBe(false));
    expect(screen.getByRole("button", { name: "Session actions for remembered" })).toBeTruthy();
    if (title === "Terminate session") {
      expect(api.killSession).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
        target: expect.objectContaining({ host_id: "unused-id" }), session_id: "known-id",
      }));
    } else {
      expect(api.killSession).not.toHaveBeenCalled();
    }
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  it.each(["Rename session…", "Remove from workspace…", "Terminate session…"])(
    "uses only the focused split folder for %s", async (action) => {
      const { source, saved } = newTabWorkspace();
      Object.assign(saved.document.sessions[1], { last_known_cwd: "/old", last_known_cwd_display: "~/old" });
      const session = { ...source, terminal_id: "left", view_id: "split" };
      Object.assign(attachment.state, { session, attachment_id: "primary" });
      attachment.session_keys.add(sessionKey(session));
      render(<TerminalPage />);
      await screen.findByRole("tab", { name: "source on local", selected: true });
      showSplitGrid(session, 160, "1");
      const [left, right] = screen.getAllByText("Terminal renderer").map((el) => el.closest<HTMLElement>(".view-pane")!);
      const connections = attachment.connect.mock.calls.length;
      const inspections = api.inspectKnownSessions.mock.calls.length;
      act(() => left.focus());
      chooseSessionAction("source", action);
      const dialog = screen.getByRole("dialog", { description: /Focused pane folder.*~\/source/ });
      expect(dialog.textContent).not.toContain("~/old");
      fireEvent.keyDown(dialog, { key: "Escape" });
      await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Session actions for source" })));

      // The sibling has not reported a shell. Never borrow the primary's path.
      act(() => right.focus());
      chooseSessionAction("source", action);
      const unknown = screen.getByRole("dialog");
      expect(unknown.textContent).not.toMatch(/Focused pane folder|Last known folder|~\/(source|old)/);
      expect(api.inspectKnownSessions).toHaveBeenCalledTimes(inspections);
      expect(attachment.connect).toHaveBeenCalledTimes(connections);
      expect(api.renameSession).not.toHaveBeenCalled();
      expect(api.killSession).not.toHaveBeenCalled();
    },
  );

  it("leaves the terminal available when publishing its pre-terminate archive fails", async () => {
    api.sessionCache.mockImplementation((action) => action.kind === "archive" && action.mode === "before_terminate"
      ? Promise.reject(new Error("Local archive could not be published"))
      : Promise.resolve({ kind: "archived" }));
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    chooseSessionAction("remembered", "Terminate session…");
    fireEvent.click(screen.getByRole("button", { name: "Terminate session" }));
    expect(await screen.findByText("Local archive could not be published")).toBeTruthy();
    expect(api.killSession).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "~/work — remembered" })).toBeTruthy();
  });

  it("cancels native close confirmation with Escape and requires a new confirmation", async () => {
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    nativeCommand(COMMAND_IDS.close);
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    nativeCommand(COMMAND_IDS.close);
    expect(screen.getByRole("dialog", { name: "Terminate session" })).toBeTruthy();
    expect(api.killSession).not.toHaveBeenCalled();
  });

  it("requires a fresh Ctrl+Shift+E key press, ignoring held repeats and composition", async () => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("Linux");
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    shortcut("KeyE");
    const dialog = screen.getByRole("dialog", { name: "Terminate session" });
    expect(dialog.textContent).toContain("Press Ctrl+Shift+E to confirm");
    fireEvent.keyDown(dialog, {
      code: "KeyE",
      ctrlKey: true,
      shiftKey: true,
      repeat: true,
    });
    fireEvent.keyDown(dialog, {
      code: "KeyE",
      ctrlKey: true,
      shiftKey: true,
      isComposing: true,
    });
    expect(api.killSession).not.toHaveBeenCalled();
    shortcut("KeyE");
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: "Session actions for remembered" }),
      ).toBeNull(),
    );
    expect(api.killSession).toHaveBeenCalledOnce();
  });

  it.each(["Rename session…", "Terminate session…", "Remove from workspace…"])("returns focus to the session menu trigger on cancelling %s", async (action) => {
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    const trigger = screen.getByRole("button", { name: "Session actions for remembered" });
    chooseSessionAction("remembered", action);
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(trigger));
    expect(api.renameSession).not.toHaveBeenCalled();
    expect(api.killSession).not.toHaveBeenCalled();
    expect(attachment.detach).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  it("keeps the next session menu focused when opened immediately after canceling", async () => {
    newTabWorkspace();
    render(<TerminalPage />);
    const name = "Session actions for last";
    const next = await screen.findByRole("button", { name });
    chooseSessionAction("first", "Terminate session…");
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    fireEvent.click(next);
    const menu = screen.getByRole("menu", { name });
    await act(() => new Promise<void>((resolve) => requestAnimationFrame(() => resolve())));
    expect(menu.contains(document.activeElement)).toBe(true);
    fireEvent.keyDown(menu, { key: "Escape" });
    expect(document.activeElement).toBe(next);
    expect(api.killSession).not.toHaveBeenCalled();
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it("returns focus to the latest trigger after two cancellations in one frame", async () => {
    newTabWorkspace();
    render(<TerminalPage />);
    const next = await screen.findByRole("button", { name: "Session actions for last" });
    for (const session of ["first", "last"]) {
      chooseSessionAction(session, "Remove from workspace…");
      fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    }
    await act(() => new Promise<void>((resolve) => requestAnimationFrame(() => resolve())));
    expect(document.activeElement).toBe(next);
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it("does not route native close into a different confirmation dialog", async () => {
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    chooseSessionAction("remembered", "Remove from workspace…");
    const dialog = screen.getByRole("dialog");
    nativeCommand(COMMAND_IDS.close);
    nativeCommand(COMMAND_IDS.close);
    expect(screen.getAllByRole("dialog")).toEqual([dialog]);
    expect(api.killSession).not.toHaveBeenCalled();
  });

  it.each([
    ["New shell", "New shell — Choose a host"],
    ["Add existing session", "Add existing session — host"],
    ["Add host", "Add host · 1/4"],
    ["Choose host to connect", "Connect host"],
  ])("returns focus to the Hosts heading after cancelling %s", async (action, title) => {
    render(<TerminalPage />);
    const control = await findSidebarAction(action);
    const trigger = action === "New shell" ? control : screen.getByRole("button", { name: "Add or manage sessions" });
    fireEvent.click(control);
    const dialog = await screen.findByRole("dialog", { name: title });
    expect(screen.queryByRole("menu", { name: "Add or manage sessions" })).toBeNull();
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(trigger));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.createSession).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  it.each(["test", "local"])("restores the New shell button on %s after Escape without contacting a host", async (host) => {
    render(<TerminalPage />);
    const button = await screen.findByRole("button", { name: `New shell on ${host}` });
    fireEvent.click(button);
    const dialog = screen.getByRole("dialog", { name: `New shell on ${host === "local" ? "Local" : host}` });
    expect(within(dialog).getByLabelText("Working directory")).toBe(document.activeElement);
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(button));
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.createSession).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  async function renderBackgroundFolder(origin: string) {
    const { saved, source } = newTabWorkspace();
    const hosts = hostSnapshot();
    const remote = { kind: "session", host_id: "test-id", session_id: source.session_id } as const;
    hosts.document.hosts[0].remote_info = remoteInfo;
    api.loadHosts.mockResolvedValue(hosts);
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: false });
    saved.document.sessions.push({
      ...saved.document.sessions[1], host_id: remote.host_id,
      last_known_cwd: "/work/Build files", last_known_cwd_display: "~/Build files",
    });
    if (origin === "background tab") saved.document.tabs.push(remote);
    render(<TerminalPage />);
    const active = await screen.findByRole("tab", { name: "source on local", selected: true });
    const tabs = screen.getAllByRole("tab");
    const connections = attachment.connect.mock.calls.length;
    const inspections = api.inspectKnownSessions.mock.calls.length;
    const trigger = origin === "sidebar"
      ? within(screen.getByRole("region", { name: "test sessions" })).getByRole("button", { name: "Session actions for source" })
      : screen.getByRole("tab", { name: "source on test", selected: false });
    return { trigger, active, tabs, connections, inspections };
  }

  it.each(["sidebar", "background tab"])("reviews the saved folder from the %s without activating a same-ID remote session", async (origin) => {
    const { trigger, active, tabs, connections, inspections } = await renderBackgroundFolder(origin);
    if (origin === "sidebar") fireEvent.click(trigger);
    else fireEvent.contextMenu(trigger);
    fireEvent.click(screen.getByRole("menuitem", { name: "New shell in this folder…" }));
    const dialog = screen.getByRole("dialog", { name: "New shell on test" });
    const directory = within(dialog).getByLabelText("Working directory");
    expect(directory).toBe(document.activeElement);
    expect(directory).toHaveProperty("value", "/work/Build files");
    fireEvent.keyDown(directory, { key: "Escape", code: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(trigger));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getAllByRole("tab")).toEqual(tabs);
    expect(screen.getByRole("tab", { selected: true })).toBe(active);
    expect(api.createSession).not.toHaveBeenCalled();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).toHaveBeenCalledTimes(inspections);
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
    expect(attachment.selectExisting).not.toHaveBeenCalled();
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it.each(["sidebar", "background tab"])("copies the exact saved path from the %s without activating its same-ID SSH session", async (origin) => {
    const user = userEvent.setup();
    const write = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue(undefined);
    const { trigger, active, tabs, connections, inspections } = await renderBackgroundFolder(origin);
    trigger.focus();
    await user.keyboard("{Shift>}{F10}{/Shift}");
    const copy = screen.getByRole("menuitem", { name: "Copy folder path" });
    expect(copy.title).toBe("/work/Build files");
    expect(copy.getAttribute("aria-description")).toBe("/work/Build files");
    expect(write).not.toHaveBeenCalled();
    copy.focus();
    await user.keyboard("{Enter}");
    const status = within(screen.getByLabelText("Workspace status"));
    expect(await status.findByText("Folder path copied")).toBeTruthy();
    expect(write).toHaveBeenCalledExactlyOnceWith("/work/Build files");
    expect(document.activeElement).toBe(trigger);
    expect(screen.getAllByRole("tab")).toEqual(tabs);
    expect(screen.getByRole("tab", { selected: true })).toBe(active);
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).toHaveBeenCalledTimes(inspections);
    expect(api.createSession).not.toHaveBeenCalled();
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
    expect(attachment.selectExisting).not.toHaveBeenCalled();
    expect(attachment.handleInput).not.toHaveBeenCalled();
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it.each(["Shift+F10", "right click"])("uses the focused split's footer folder in Focus Mode with %s", async (gesture) => {
    const user = userEvent.setup();
    const write = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue(undefined);
    const { source } = newTabWorkspace();
    const session = { ...source, terminal_id: "left", view_id: "split" };
    Object.assign(attachment.state, { session, attachment_id: "primary" });
    attachment.session_keys.add(sessionKey(session));
    vi.spyOn(paneAttachments, "useAttachment").mockReturnValue({
      ...attachment, connection_attempt: 1, has_cached_content: false, reconnectOnInteraction: vi.fn(),
      state: {
        ...initialAttachmentState(), session: { ...session, terminal_id: "right" }, phase: "attached", attachment_id: "sibling",
        shell_state: {
          shell_type: "zsh", cwd: "/work/Build files", cwd_display: "~/Build files",
          running_command: null, prompt_phase: "at_prompt", tui_hint: "inline", revision: "1", observed_sequence: "0",
        },
      },
    });
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "source on local", selected: true });
    showSplitGrid(session, 160, "1");
    const status = within(screen.getByLabelText("Workspace status"));
    await user.click(status.getByRole("button", { name: "Enter Focus Mode" }));
    fireEvent.focus(screen.getAllByText("Terminal renderer")[1]);
    const folder = status.getByRole("button", { name: "Copy folder path" });
    expect(folder.getAttribute("aria-description")).toBe("/work/Build files");
    const connections = attachment.connect.mock.calls.length;
    if (gesture === "Shift+F10") {
      folder.focus();
      await user.keyboard("{Shift>}{F10}{/Shift}");
    } else {
      fireEvent.contextMenu(folder);
    }
    const menu = within(screen.getByRole("menu"));
    const review = menu.getByRole("menuitem", { name: "New shell in this folder…" });
    const copy = menu.getByRole("menuitem", { name: "Copy folder path" });
    expect(copy.getAttribute("aria-description")).toBe("/work/Build files");
    expect(review.textContent).toContain("~/Build files");
    expect(write).not.toHaveBeenCalled();
    if (gesture === "Shift+F10") {
      expect(document.activeElement).toBe(review);
      await user.keyboard("{Enter}");
      const dialog = within(screen.getByRole("dialog", { name: "New shell on Local" }));
      expect(dialog.getByLabelText("Working directory")).toHaveProperty("value", "/work/Build files");
      await user.keyboard("{Escape}");
      await waitFor(() => expect(document.activeElement).toBe(folder));
      expect(write).not.toHaveBeenCalled();
    } else {
      await user.click(copy);
      expect(write).toHaveBeenCalledExactlyOnceWith("/work/Build files");
    }
    expect(screen.queryByRole("menu")).toBeNull();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(status.getByRole("button", { name: "Exit Focus Mode" })).toBeTruthy();
    expect(api.createSession).not.toHaveBeenCalled();
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
    expect(attachment.handleInput).not.toHaveBeenCalled();
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it.each([null, "/bad\npath"])("does not offer footer folder actions for an unusable path (%s)", async (cwd) => {
    newTabWorkspace();
    Object.assign(attachment.state.shell_state!, { cwd, cwd_display: "~/label" });
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "source on local", selected: true });
    const status = within(screen.getByLabelText("Workspace status"));
    fireEvent.contextMenu(status.getByTitle("~/label"));
    expect(screen.queryByRole("menu")).toBeNull();
    expect(api.createSession).not.toHaveBeenCalled();
  });

  it("copies the live path instead of its saved value and lets the user retry a denied write", async () => {
    userEvent.setup();
    const write = vi.spyOn(navigator.clipboard, "writeText").mockRejectedValueOnce(new Error("Denied"))
      .mockResolvedValue(undefined);
    const { saved } = newTabWorkspace();
    saved.document.sessions[1].last_known_cwd = "/stale";
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Session actions for source" });
    chooseSessionAction("source", "Copy folder path");
    await screen.findByText("Could not copy folder path");
    chooseSessionAction("source", "Copy folder path");
    await screen.findByText("Folder path copied");
    expect(screen.queryByText("Could not copy folder path")).toBeNull();
    expect(write.mock.calls).toEqual([["/source"], ["/source"]]);
    expect(api.createSession).not.toHaveBeenCalled();
  });

  it.each(["attached", "disconnected"] as const)("only marks the current folder on a live pane (%s)", async (phase) => {
    newTabWorkspace();
    attachment.state.phase = phase;
    render(<TerminalPage />);
    fireEvent.click(await screen.findByRole("button", { name: "New shell on local" }));
    const dialog = within(screen.getByRole("dialog", { name: "New shell on Local" }));
    const row = dialog.getByRole("option", { name: /source/ });
    expect(row.getAttribute("aria-label")?.includes("Current")).toBe(phase === "attached");
    expect(dialog.getByLabelText("Working directory")).toHaveProperty("value", "");
    expect(api.createSession).not.toHaveBeenCalled();
  });

  it("starts a shell only after reviewing and editing the live folder from the session row", async () => {
    const { saved } = newTabWorkspace();
    saved.document.sessions[1].last_known_cwd = "/stale";
    api.createSession.mockResolvedValue(newSession());
    render(<TerminalPage />);
    const add = await screen.findByRole<HTMLButtonElement>("button", { name: "New tab in current folder" });
    await waitFor(() => expect(add.disabled).toBe(false));
    chooseSessionAction("source", "New shell in this folder…");
    const dialog = within(screen.getByRole("dialog", { name: "New shell on Local" }));
    const directory = dialog.getByLabelText("Working directory");
    expect(directory).toHaveProperty("value", "/source");
    fireEvent.change(directory, { target: { value: "/source/docs" } });
    expect(api.createSession).not.toHaveBeenCalled();
    fireEvent.click(dialog.getByRole("button", { name: "Create shell" }));
    await screen.findByRole("tab", { name: "created-shell on local", selected: true });
    expect(api.createSession).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      target: { kind: "local" }, working_directory: "/source/docs",
    }));
    expect(api.updateWorkspace.mock.lastCall?.[1].sessions).toContainEqual(expect.objectContaining({
      session_id: newSession().session_id, last_known_cwd: "/source/docs", last_known_cwd_display: null,
    }));
    expect(screen.getAllByRole("tab").map((tab) => tab.getAttribute("aria-label"))).toEqual([
      "first on local", "source on local", "created-shell on local", "Saved task on Local", "last on local",
    ]);
    expect(api.probeSshHost).not.toHaveBeenCalled();
  });

  it("opens a reviewed shell next to the background source without first selecting it", async () => {
    const { saved } = newTabWorkspace();
    api.createSession.mockResolvedValue(newSession());
    render(<TerminalPage />);
    const first = await screen.findByRole("tab", { name: "first on local", selected: false });
    fireEvent.contextMenu(first);
    fireEvent.click(screen.getByRole("menuitem", { name: "New shell in this folder…" }));
    const dialog = within(screen.getByRole("dialog", { name: "New shell on Local" }));
    expect(dialog.getByLabelText("Working directory")).toHaveProperty("value", "/first");
    expect(first.getAttribute("aria-selected")).toBe("false");
    fireEvent.click(dialog.getByRole("button", { name: "Create shell" }));
    await screen.findByRole("tab", { name: "created-shell on local", selected: true });
    expect(screen.getAllByRole("tab")[1].getAttribute("aria-label")).toBe("created-shell on local");
    await waitFor(() => expect(api.updateWorkspace).toHaveBeenCalledWith(expect.anything(), expect.objectContaining({
      tabs: [saved.document.tabs[0], { kind: "session", host_id: "local", session_id: newSession().session_id },
        ...saved.document.tabs.slice(1)],
    })));
  });

  it("permits offline copy alone when a remote session has no verified host identity", async () => {
    const user = userEvent.setup();
    const write = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue(undefined);
    const { saved } = newTabWorkspace();
    const remote = { kind: "session", host_id: "test-id", session_id: "other" } as const;
    saved.document.sessions.push({ ...saved.document.sessions[0], ...remote, name: "other" });
    saved.document.tabs.push(remote);
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: false });
    render(<TerminalPage />);
    fireEvent.contextMenu(await screen.findByRole("tab", { name: "other on test", selected: false }));
    expect(screen.queryByRole("menuitem", { name: "New shell in this folder…" })).toBeNull();
    await user.click(screen.getByRole("menuitem", { name: "Copy folder path" }));
    expect(write).toHaveBeenCalledExactlyOnceWith("/first");
    expect(api.probeSshHost).not.toHaveBeenCalled();
  });

  it("does not substitute the active folder for a background tab with only a display label", async () => {
    const { saved } = newTabWorkspace();
    saved.document.sessions[0].last_known_cwd = null;
    render(<TerminalPage />);
    fireEvent.contextMenu(await screen.findByRole("tab", { name: "first on local", selected: false }));
    const menu = within(screen.getByRole("menu"));
    expect(menu.queryByRole("menuitem", { name: "New shell in this folder…" })).toBeNull();
    expect(menu.queryByRole("menuitem", { name: "Copy folder path" })).toBeNull();
    expect(menu.getByRole("menuitem", { name: "Close tab" })).toBeTruthy();
    expect(api.createSession).not.toHaveBeenCalled();
  });

  it("opens new-shell quick input from its shortcut and blocks other commands until cancelled", async () => {
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    shortcut("KeyN");
    const dialog = screen.getByRole("dialog", {
      name: "New shell — Choose a host",
    });
    expect(document.querySelector("main")?.hasAttribute("inert")).toBe(true);
    shortcut("KeyP");
    shortcut("KeyN");
    shortcut("KeyE", detectShortcutPlatform() !== "macos");
    nativeCommand(COMMAND_IDS.close);
    expect(screen.getAllByRole("dialog")).toEqual([dialog]);
    expect(api.createSession).not.toHaveBeenCalled();
    expect(api.killSession).not.toHaveBeenCalled();
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.querySelector("main")?.hasAttribute("inert")).toBe(false);
    shortcut("KeyN");
    expect(document.activeElement).toBe(screen.getByRole("combobox", { name: "Filter hosts" }));
    expect(screen.getByRole("option", { name: "Local", selected: true })).toBeTruthy();
  });

  it("routes palette New Shell to a chosen remote without contacting other hosts", async () => {
    const target = {
      kind: "ssh" as const,
      destination: "test",
      host_id: "test-id",
      host_name: "test",
      method_id: "default",
    };
    const verified = { ...target, remote_info: remoteInfo };
    const created = newSession(verified);
    api.createSession.mockResolvedValue(created);
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    shortcut("KeyP");
    fireEvent.change(
      screen.getByRole("combobox", { name: "Search commands" }),
      {
        target: { value: "New Shell" },
      },
    );
    fireEvent.click(screen.getByRole("option", { name: /New Shell/ }));
    expect(
      screen.queryByRole("dialog", { name: "Command palette" }),
    ).toBeNull();
    fireEvent.click(screen.getByRole("option", { name: "test" }));
    fireEvent.change(screen.getByLabelText("Working directory"), {
      target: { value: "/remote/work" },
    });
    expect(api.createSession).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Create shell" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(api.createSession).toHaveBeenCalledExactlyOnceWith({
      target: verified,
      working_directory: "/remote/work",
      terminal_size: {
        columns: 80,
        rows: 24,
        pixel_width: null,
        pixel_height: null,
      },
    });
    expect(attachment.connect).toHaveBeenCalledExactlyOnceWith(created, {
      resize_with_window: true,
    });
    expect(api.updateWorkspace.mock.lastCall?.[1].sessions).toContainEqual(expect.objectContaining({
      session_id: created.session_id, last_known_cwd: "/remote/work",
    }));
    expect(api.listSessions).not.toHaveBeenCalled();
    expect(api.probeSshHost).toHaveBeenCalledExactlyOnceWith(target, expect.any(String), expect.any(Function));
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
  });

  it("keeps backend failures in the dialog for correction and retry", async () => {
    api.createSession
      .mockRejectedValueOnce({ message: "Cannot open directory" })
      .mockResolvedValue(newSession());
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    fireEvent.click(sidebarAction("New shell"));
    fireEvent.click(screen.getByRole("option", { name: "Local" }));
    fireEvent.change(screen.getByLabelText("Working directory"), {
      target: { value: "/missing" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Create shell" }));
    expect((await screen.findByRole("alert")).textContent).toBe(
      "Cannot open directory",
    );
    expect(attachment.connect).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("Working directory"), {
      target: { value: "/work" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Create shell" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(api.createSession).toHaveBeenCalledTimes(2);
    expect(attachment.connect).toHaveBeenCalledOnce();
  });

  it("does not offer another creation when opening the already-created shell fails", async () => {
    const created = newSession();
    api.createSession.mockResolvedValue(created);
    attachment.connect.mockRejectedValueOnce(
      new Error("Connection interrupted"),
    );
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    fireEvent.click(sidebarAction("New shell"));
    fireEvent.click(screen.getByRole("option", { name: "Local" }));
    fireEvent.click(screen.getByRole("button", { name: "Create shell" }));
    await screen.findByText(/was created, but opening its tab failed/);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(api.createSession).toHaveBeenCalledOnce();
    fireEvent.click(
      screen.getByRole("button", { name: "Shell — created-shell" }),
    );
    await waitFor(() => expect(attachment.connect).toHaveBeenCalledTimes(2));
    expect(api.createSession).toHaveBeenCalledOnce();
    expect(api.killSession).not.toHaveBeenCalled();
  });

  it("keeps unused SSH config projections out of the sidebar while offering them in pickers", async () => {
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Host actions for test" });
    expect(screen.queryByRole("button", { name: "Host actions for only-in-ssh-config" })).toBeNull();
    expect(screen.queryByRole("region", { name: "only-in-ssh-config sessions" })).toBeNull();
    fireEvent.click(sidebarAction("New shell"));
    expect(screen.getByRole("option", { name: "only-in-ssh-config" })).toBeTruthy();
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(screen.queryByRole("region", { name: "only-in-ssh-config sessions" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Remove only-in-ssh-config" })).toBeNull();
    expect(api.updateHosts).not.toHaveBeenCalled();
    expect(api.updateWorkspace).not.toHaveBeenCalled();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  const tailscaleDevice = {
    node_id: "n-tail-builder", name: "Tailnet builder", dns_name: "builder.tail.ts.net",
    addresses: ["100.64.0.8"], online: true, os: "linux",
  };

  it.each(["method", "linked", "missing", "disconnected", "unverified"])(
    "defers only Tailscale-dependent startup work until discovery completes (%s)", async (scenario) => {
      const hosts = hostSnapshot();
      const method = hosts.document.hosts[0].connection_methods[0];
      if (scenario === "linked") {
        method.target.gateway_route = [
          { host_id: tailscaleHostId(tailscaleDevice.node_id), method_id: "tailscale", mode: "automatic" },
          { vpn_connection_id: "office" },
        ];
      } else method.tailscale_node_id = tailscaleDevice.node_id;
      api.loadHosts.mockResolvedValue(hosts);
      const saved = snapshot();
      const local = { host_id: "local", session_id: "other" };
      saved.document.schema_version = 10;
      if (scenario !== "unverified") saved.document.host_identities = [{ host_id: "test-id", remote_info: remoteInfo }];
      saved.document.sessions.push({ ...local, name: "other", last_known_cwd: null, last_known_cwd_display: null });
      saved.document.tabs.push(local);
      saved.document.attached_tabs = [
        { host_id: "test-id", session_id: "known-id", resize_with_window: true },
        { ...local, resize_with_window: false },
      ];
      const forward: WorkspacePortForward = {
        host_id: "test-id", forward_id: "web", enabled: true, name: "Web", bind_address: "127.0.0.1",
        local_port: 8400, remote_host: "localhost", remote_port: 80,
      };
      saved.document.port_forwards = [forward, { ...forward, host_id: "unused-id", forward_id: "other", local_port: 8401 }];
      api.loadWorkspace.mockResolvedValue(saved);
      let finish!: (value: TailscaleDeviceCatalog) => void;
      api.listTailscaleDevices.mockReturnValue(new Promise<TailscaleDeviceCatalog>((resolve) => { finish = resolve; }));
      if (scenario === "disconnected") api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: false });
      render(<StrictMode><TerminalPage /></StrictMode>);
      await waitFor(() => expect(attachment.restoreBackground).toHaveBeenCalledOnce());
      await waitFor(() => expect(api.configurePortForward).toHaveBeenCalled());
      expect(api.configurePortForward).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ host_id: "unused-id" }), expect.anything(), true);
      expect(attachment.connect).not.toHaveBeenCalled();
      await act(async () => finish({ devices: scenario === "missing" ? [] : [tailscaleDevice], warnings: [], state: "available" }));
      if (scenario === "missing") {
        expect(api.configurePortForward).toHaveBeenCalledOnce();
        expect(api.sshConnectionStatus).not.toHaveBeenCalledWith(expect.objectContaining({ host_id: "test-id" }));
      } else {
        const expected = expect.objectContaining(scenario === "linked" ? {
          host_id: "test-id", gateways: [
            expect.objectContaining({ hostname: tailscaleDevice.addresses[0] }),
            expect.objectContaining({ kind: "vpn", vpn_connection_id: "office" }),
          ],
        } : { host_id: "test-id", tailscale_node_id: tailscaleDevice.node_id, hostname: tailscaleDevice.addresses[0] });
        await waitFor(() => expect(api.sshConnectionStatus).toHaveBeenCalledWith(expected));
        await waitFor(() => expect(api.configurePortForward).toHaveBeenCalledWith(expected, forward, true));
        expect(api.configurePortForward).toHaveBeenCalledTimes(2);
      }
      if (scenario === "method" || scenario === "linked") {
        await waitFor(() => expect(attachment.connect).toHaveBeenCalledExactlyOnceWith(
          expect.objectContaining({ session_id: "known-id", target: expect.objectContaining({ remote_info: remoteInfo }) }),
          { resize_with_window: true, resize_control: true, exact_session_id: true },
        ));
      } else expect(attachment.connect).not.toHaveBeenCalled();
      expect(api.probeSshHost).not.toHaveBeenCalled();
      expect(api.connectVpn).not.toHaveBeenCalled();
    },
  );

  it.each(["Add host", "Choose host to connect", "New shell", "Add existing session"])("offers Tailscale separately in %s without connecting or saving", async (button) => {
    api.listTailscaleDevices.mockResolvedValue({ devices: [
      tailscaleDevice,
      { ...tailscaleDevice, node_id: "offline", name: "Offline device", online: false },
      { ...tailscaleDevice, node_id: "unknown", name: "Unknown device", online: null },
    ], warnings: [], state: "available" });
    render(<TerminalPage />);
    fireEvent.click(await findSidebarAction(button));
    const group = await screen.findByRole("group", { name: "Tailscale · Virtual" });
    expect(within(group).getByRole("option", { name: /Tailnet builder/ })).toBeTruthy();
    expect(screen.queryByRole("option", { name: /Offline device|Unknown device/ })).toBeNull();
    expect(screen.queryByRole("region", { name: "Tailnet builder sessions" })).toBeNull();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.updateHosts).not.toHaveBeenCalled();
    expect(api.updateWorkspace).not.toHaveBeenCalled();
  });

  it("refreshes peers when this daemon joins or leaves a tailnet, without polling unchanged leases", async () => {
    const profile = { connection_id: "tail", name: "Office", provider: "tailscale", hostname: "office", accept_routes: false };
    const active = { ...profile, container_id: "container", container_name: "office", state: "connected", running: true,
      endpoint: "socks5h://127.0.0.1:49152", locally_connected: true, shared_container: true };
    const managed = { ...tailscaleDevice, node_id: "vpn_scoped", vpn_connection_id: "tail", vpn_name: "Office" };
    api.loadVpnConnections.mockResolvedValue({ revision: "one", connections: [profile] });
    api.vpnStatus.mockResolvedValue({ supports_multiple: true, connections: [], supported_providers: ["tailscale"] });
    render(<TerminalPage />);
    fireEvent.click(await screen.findByRole("button", { name: "VPN" }));
    await screen.findByRole("button", { name: "Connect Office" });
    const refresh = screen.getByRole("button", { name: "Refresh VPN" });
    expect(api.listTailscaleDevices).toHaveBeenCalledTimes(1);
    api.vpnStatus.mockResolvedValue({ supports_multiple: true, connections: [active], supported_providers: ["tailscale"] });
    api.listTailscaleDevices.mockResolvedValue({ devices: [managed], warnings: [], state: "available" });
    await act(async () => fireEvent.click(refresh));
    await waitFor(() => expect(api.listTailscaleDevices).toHaveBeenCalledTimes(2));
    await act(async () => fireEvent.click(refresh));
    expect(api.listTailscaleDevices).toHaveBeenCalledTimes(2);
    api.vpnStatus.mockResolvedValue({ supports_multiple: true, connections: [{ ...active, locally_connected: false }],
      supported_providers: ["tailscale"] });
    api.listTailscaleDevices.mockResolvedValue({ devices: [], warnings: [], state: "not_running" });
    await act(async () => fireEvent.click(refresh));
    await waitFor(() => expect(api.listTailscaleDevices).toHaveBeenCalledTimes(3));
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.connectVpn).not.toHaveBeenCalled();
    expect(api.updateHosts).not.toHaveBeenCalled();
  });

  it("refreshes Tailscale on every Add host opening and replaces stale suggestions with online peers", async () => {
    let finishRefresh!: (catalog: TailscaleDeviceCatalog) => void;
    const newDevice = { ...tailscaleDevice, node_id: "new-device", name: "New online device" };
    api.listTailscaleDevices
      .mockResolvedValueOnce({ devices: [tailscaleDevice], warnings: [], state: "available" })
      .mockImplementationOnce(() => new Promise<TailscaleDeviceCatalog>((resolve) => { finishRefresh = resolve; }))
      .mockResolvedValue({ devices: [tailscaleDevice, { ...newDevice, online: false }], warnings: [], state: "available" });
    render(<TerminalPage />);
    fireEvent.click(await findSidebarAction("New shell"));
    await screen.findByRole("option", { name: /Tailnet builder/ });
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(api.listTailscaleDevices).toHaveBeenCalledTimes(1);

    fireEvent.click(sidebarAction("Add host"));
    expect(api.listTailscaleDevices).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("option", { name: /Tailnet builder/ })).toBeNull();
    expect(screen.getByText("Discovering hosts…")).toBeTruthy();
    expect((screen.getByLabelText("SSH host") as HTMLInputElement).disabled).toBe(false);
    await act(async () => finishRefresh({
      devices: [{ ...tailscaleDevice, online: false }, newDevice], warnings: [], state: "available",
    }));
    await screen.findByRole("option", { name: /New online device/ });
    expect(screen.queryByRole("option", { name: /Tailnet builder/ })).toBeNull();
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });

    fireEvent.click(sidebarAction("Add host"));
    expect(api.listTailscaleDevices).toHaveBeenCalledTimes(3);
    await screen.findByRole("option", { name: /Tailnet builder/ });
    expect(screen.queryByRole("option", { name: /New online device/ })).toBeNull();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.updateHosts).not.toHaveBeenCalled();
    expect(api.updateWorkspace).not.toHaveBeenCalled();
  });

  it.each([undefined, "profile"])("connects a Tailscale projection for a new shell without saving it (VPN %s)", async (vpn_connection_id) => {
    api.listTailscaleDevices.mockResolvedValue({ devices: [{ ...tailscaleDevice, vpn_connection_id }], warnings: [], state: "available" });
    api.createSession.mockImplementation(async (request: { target: ConnectionTarget }) => newSession(request.target));
    render(<TerminalPage />);
    fireEvent.click(await findSidebarAction("New shell"));
    fireEvent.click(await screen.findByRole("option", { name: /Tailnet builder/ }));
    fireEvent.click(screen.getByRole("button", { name: "Create shell" }));
    await screen.findByRole("textbox", { name: "SSH user" });
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    await waitFor(() => expect(api.createSession).toHaveBeenCalledOnce());
    expect(api.createSession.mock.calls[0][0].target.vpn_connection_id).toBe(vpn_connection_id);
    expect(api.createSession.mock.calls[0][0].target).toMatchObject({
      host_id: tailscaleHostId(tailscaleDevice.node_id), method_id: "tailscale",
      tailscale_node_id: tailscaleDevice.node_id, hostname: "100.64.0.8", remote_info: remoteInfo,
    });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getByRole("region", { name: "Tailnet builder sessions" })).toBeTruthy();
    expect(api.updateHosts).not.toHaveBeenCalled();
  });

  it("keeps Add host on the selected VPN through overlapping peer refreshes during authentication", async () => {
    const profile = { connection_id: "tail", name: "Office", provider: "tailscale", hostname: "office", accept_routes: false };
    const device = { ...tailscaleDevice, node_id: "vpn_scoped", vpn_connection_id: "tail", vpn_name: "Office" };
    const active = { ...profile, state: "connected", running: true, endpoint: "socks5h://127.0.0.1:49152",
      container_name: "office", locally_connected: true, shared_container: true };
    const status = (container_id: string) => ({ supports_multiple: true, supported_providers: ["tailscale"],
      connections: [{ ...active, container_id }] });
    api.loadVpnConnections.mockResolvedValue({ revision: "one", connections: [profile] });
    api.vpnStatus.mockResolvedValue(status("first"));
    api.listTailscaleDevices.mockResolvedValue({ devices: [device], warnings: [], state: "available" });
    render(<TerminalPage />);
    const vpn = await screen.findByRole("button", { name: "VPN" });
    await waitFor(() => expect(vpn.getAttribute("aria-description")).toBe("Connected"));
    fireEvent.click(sidebarAction("Add host"));
    fireEvent.click(await screen.findByRole("option", { name: /Tailnet builder.*Office/ }));
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    fireEvent.change(screen.getByRole("textbox", { name: "SSH user" }), { target: { value: "developer" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));

    const pending: ((value: TailscaleDeviceCatalog) => void)[] = [];
    api.listTailscaleDevices.mockImplementation(() => new Promise<TailscaleDeviceCatalog>((resolve) => pending.push(resolve)));
    api.vpnStatus.mockResolvedValue(status("second"));
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    await waitFor(() => expect(pending).toHaveLength(1));
    fireEvent.click(screen.getByRole("option", { name: /SSH config \/ agent/ }));
    expect(screen.getByText("Checking for this Tailscale device…")).toBeTruthy();
    api.vpnStatus.mockResolvedValue(status("third"));
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    await waitFor(() => expect(pending).toHaveLength(2));
    await act(async () => pending[0]({ devices: [device], warnings: [], state: "available" }));
    expect(api.probeSshHost).not.toHaveBeenCalled();
    await act(async () => pending[1]({ devices: [{ ...device, addresses: ["100.64.0.9"] }], warnings: [], state: "available" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(api.probeSshHost).toHaveBeenCalledOnce();
    expect(api.probeSshHost.mock.calls[0][0]).toMatchObject({
      tailscale_node_id: device.node_id, hostname: "100.64.0.9", vpn_connection_id: "tail", user: "developer",
    });
    expect(api.updateHosts).toHaveBeenCalledOnce();
    expect(api.connectVpn).not.toHaveBeenCalled();
  });

  it("promotes a named Tailscale host while retaining its method for immediate session discovery", async () => {
    api.listTailscaleDevices.mockResolvedValue({ devices: [tailscaleDevice], warnings: [], state: "available" });
    api.listSessions.mockResolvedValue({ sessions: [], shell_states: {} });
    render(<TerminalPage />);
    fireEvent.click(await findSidebarAction("Add host"));
    fireEvent.click(await screen.findByRole("option", { name: /Tailnet builder/ }));
    fireEvent.change(screen.getByLabelText("Host name"), { target: { value: "Private builder" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    fireEvent.change(screen.getByRole("textbox", { name: "SSH user" }), { target: { value: "developer" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    fireEvent.click(screen.getByRole("option", { name: /Direct/ }));
    fireEvent.click(screen.getByRole("option", { name: /SSH config \/ agent/ }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const saved = api.updateHosts.mock.calls.slice(-1)[0][1] as HostCatalogDocument;
    expect(saved.hosts.find((host) => host.name === "Private builder")).toMatchObject({
      host_id: tailscaleHostId(tailscaleDevice.node_id), preferred_method_id: "tailscale",
      connection_methods: [{ method_id: "tailscale", tailscale_node_id: tailscaleDevice.node_id, target: { user: "developer" } }],
    });
    fireEvent.click(sidebarAction("Add existing session"));
    fireEvent.click(screen.getByRole("option", { name: /Private builder/ }));
    await waitFor(() => expect(api.listSessions).toHaveBeenCalledOnce());
    expect(api.listSessions.mock.calls[0][0]).toMatchObject({
      host_id: tailscaleHostId(tailscaleDevice.node_id), method_id: "tailscale", remote_info: remoteInfo,
    });
    await screen.findByRole("option", { name: "Done" });
  });

  async function openConnectionPicker(query: string) {
    await screen.findByRole("button", { name: "Host actions for test" });
    shortcut("KeyP");
    fireEvent.change(screen.getByRole("combobox", { name: "Search commands" }), { target: { value: "Connect Host" } });
    fireEvent.click(screen.getByRole("option", { name: /Connect Host/ }));
    const picker = within(await screen.findByRole("dialog", { name: "Connect host" }));
    fireEvent.change(picker.getByRole("combobox", { name: "Filter hosts" }), { target: { value: query } });
    return picker;
  }

  async function chooseProjectedConnection() {
    const picker = await openConnectionPicker("CoNfiG");
    fireEvent.click(picker.getByRole("option", { name: "only-in-ssh-config" }));
  }

  async function expectRestoredHostPicker(query: string, name: string) {
    const picker = within(await screen.findByRole("dialog", { name: "Connect host" }));
    const search = picker.getByRole<HTMLInputElement>("combobox", { name: "Filter hosts" });
    expect(document.activeElement).toBe(search);
    expect(search.value).toBe(query);
    expect(search.getAttribute("aria-activedescendant")).toBe(picker.getByRole("option", { name, selected: true }).id);
  }

  it("returns to the selected host and filter when cancelling method selection from Commands", async () => {
    const hosts = hostSnapshot();
    hosts.document.hosts[1].connection_methods.push({
      method_id: "backup", name: "Backup", target: { kind: "ssh", destination: "backup.example" },
    });
    api.loadHosts.mockResolvedValue(hosts);
    render(<TerminalPage />);
    const picker = await openConnectionPicker("SaVeD");
    fireEvent.click(picker.getByRole("option", { name: "unused", selected: false }));
    await screen.findByRole("option", { name: /Backup/ });
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    await expectRestoredHostPicker("SaVeD", "unused");
    expect(api.probeSshHost).not.toHaveBeenCalled();
  });

  it.each([
    ["Add host", false],
    ["Choose host to connect", true],
    ["New shell", true],
    ["Add existing session", true],
  ] as const)("labels virtual projections explicitly in the %s selector", async (button, includesSaved) => {
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Host actions for test" });
    fireEvent.click(sidebarAction(button));
    const virtual = screen.getByRole("group", { name: "SSH config · Virtual" });
    expect(within(virtual).getByRole("option", { name: "only-in-ssh-config" })).toBeTruthy();
    if (includesSaved) {
      const saved = screen.getByRole("group", { name: "Saved hosts" });
      expect(within(saved).getByRole("option", { name: "test" })).toBeTruthy();
      expect(within(saved).queryByRole("option", { name: "only-in-ssh-config" })).toBeNull();
    }
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.updateHosts).not.toHaveBeenCalled();
  });

  it("reveals a projected host after a successful connection without saving its definition", async () => {
    let finish!: (identity: typeof remoteInfo) => void;
    api.probeSshHost.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    render(<TerminalPage />);
    await chooseProjectedConnection();
    expect(screen.queryByRole("region", { name: "only-in-ssh-config sessions" })).toBeNull();
    await waitFor(() => expect(api.probeSshHost).toHaveBeenCalledOnce());
    expect(screen.getByRole("dialog", { name: "Connecting to host" })).toBeTruthy();
    await act(async () => finish(remoteInfo));
    expect(await screen.findByRole("status", { name: "Host connection for only-in-ssh-config: SSH connected" })).toBeTruthy();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(api.probeSshHost).toHaveBeenCalledOnce();
    expect(api.updateHosts).not.toHaveBeenCalled();
    for (const [, saved] of api.updateWorkspace.mock.calls) {
      expect(saved.hosts).toBeUndefined();
      expect(saved.host_identities).not.toContainEqual(expect.objectContaining({ host_id: projectedHostId("only-in-ssh-config") }));
    }
  });

  it("keeps a projection hidden after a failed connection", async () => {
    api.probeSshHost.mockRejectedValueOnce(new Error("Connection refused"));
    render(<TerminalPage />);
    await chooseProjectedConnection();
    await screen.findByRole("dialog", { name: "Could not connect" });
    expect(screen.queryByRole("region", { name: "only-in-ssh-config sessions" })).toBeNull();
    expect(api.updateHosts).not.toHaveBeenCalled();
  });

  it("restores the host picker after cancelling SSH even if verification finishes later", async () => {
    let finish!: (identity: typeof remoteInfo) => void;
    api.probeSshHost.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    render(<TerminalPage />);
    await chooseProjectedConnection();
    await waitFor(() => expect(api.probeSshHost).toHaveBeenCalledOnce());
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    await screen.findByRole("dialog", { name: "Connect host" });
    await act(async () => finish(remoteInfo));
    await expectRestoredHostPicker("CoNfiG", "only-in-ssh-config");
    expect(screen.queryByRole("region", { name: "only-in-ssh-config sessions" })).toBeNull();
    expect(api.cancelSshProbe).toHaveBeenCalled();
    expect(api.updateHosts).not.toHaveBeenCalled();
    expect(api.updateWorkspace).not.toHaveBeenCalled();
  });

  it.each([false, true])("pins a projected host before creating its first shell (promoted: %s)", async (promoted) => {
    const host_id = projectedHostId("only-in-ssh-config");
    if (promoted) {
      const catalog = hostSnapshot();
      catalog.document.hosts.push({
        host_id, name: "only-in-ssh-config", preferred_method_id: "ssh_config",
        connection_methods: [{ method_id: "ssh_config", name: "SSH config", target: { kind: "ssh", destination: "only-in-ssh-config" } }],
      });
      api.loadHosts.mockResolvedValue(catalog);
    }
    let finish!: (identity: typeof remoteInfo) => void;
    api.probeSshHost.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    api.createSession.mockImplementation(async (request: { target: ConnectionTarget }) => newSession(request.target));
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Host actions for test" });
    fireEvent.click(sidebarAction("New shell"));
    fireEvent.click(screen.getByRole("option", { name: "only-in-ssh-config" }));
    fireEvent.click(screen.getByRole("button", { name: "Create shell" }));
    await waitFor(() => expect(api.probeSshHost).toHaveBeenCalledOnce());
    expect(api.createSession).not.toHaveBeenCalled();
    await act(async () => finish(remoteInfo));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(api.createSession).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      target: expect.objectContaining({ host_id, remote_info: remoteInfo }),
    }));
    const saved = api.updateWorkspace.mock.calls.slice(-1)[0]![1] as WorkspaceDocument;
    expect(saved.host_identities).toContainEqual({ host_id, remote_info: remoteInfo });
    expect(saved.sessions).toContainEqual(expect.objectContaining({ host_id, session_id: "created-id" }));
    if (!promoted) expect(api.updateHosts).not.toHaveBeenCalled();
    const menu = await openHostActions("only-in-ssh-config");
    expect(await within(menu).findByRole("menuitem", { name: "Disconnect host only-in-ssh-config" })).toBeTruthy();
  });

  it.each(["session", "task", "forward"])("keeps SSH config projections with a %s reference visible", async (reference) => {
    const host_id = projectedHostId("only-in-ssh-config");
    const saved = snapshot();
    if (reference === "session") {
      saved.document.sessions[0].host_id = host_id;
      saved.document.tabs = [{ host_id, session_id: "known-id" }];
      saved.document.active_tab = saved.document.tabs[0];
    } else if (reference === "task") {
      saved.document.task_references = [{ host_id, task_id: "remote-task", definition_id: null, applied_revision: null, is_default: false }];
    } else {
      saved.document.port_forwards = [{ host_id, forward_id: "remote-port", name: "Web", enabled: false, bind_address: "127.0.0.1", local_port: 8080, remote_host: "localhost", remote_port: 80 }];
    }
    api.loadWorkspace.mockResolvedValue(saved);
    render(<TerminalPage />);
    expect(await screen.findByRole("button", { name: "Host actions for only-in-ssh-config" })).toBeTruthy();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.updateHosts).not.toHaveBeenCalled();
    expect(api.updateWorkspace).not.toHaveBeenCalled();
  });

  it("verifies a projected host before discovery and saves both selected sessions and folders in one write", async () => {
    const host_id = projectedHostId("only-in-ssh-config");
    let finish!: (identity: typeof remoteInfo) => void;
    api.probeSshHost.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    api.listSessions.mockImplementation(async (target: ConnectionTarget) => discoveredSessions(target));
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Host actions for test" });
    fireEvent.click(sidebarAction("Add existing session"));
    fireEvent.click(screen.getByRole("option", { name: "only-in-ssh-config" }));
    await waitFor(() => expect(api.probeSshHost).toHaveBeenCalledOnce());
    expect(api.listSessions).not.toHaveBeenCalled();
    expect(api.updateWorkspace).not.toHaveBeenCalled();
    await act(async () => finish(remoteInfo));
    const first = await screen.findByRole("checkbox", { name: /created-shell/ });
    // Host verification can persist its own changes before the import.
    api.updateWorkspace.mockClear();
    fireEvent.click(first);
    fireEvent.click(screen.getByRole("checkbox", { name: /test-runner/ }));
    expect(api.updateWorkspace).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Add 2 sessions" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(api.updateWorkspace).toHaveBeenCalledOnce();
    expect(api.probeSshHost).toHaveBeenCalledOnce();
    expect(api.listSessions).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ host_id, remote_info: remoteInfo }));
    expect(api.probeSshHost.mock.invocationCallOrder[0]).toBeLessThan(api.listSessions.mock.invocationCallOrder[0]);
    expect(api.updateHosts).not.toHaveBeenCalled();
    const saved = api.updateWorkspace.mock.calls[0][1] as WorkspaceDocument;
    expect(saved.host_identities).toContainEqual({ host_id, remote_info: remoteInfo });
    expect(saved.sessions).toMatchObject([
      { host_id, session_id: "created-id", name: "created-shell", last_known_cwd: "/work/app", last_known_cwd_display: "~/app" },
      { host_id, session_id: "known-id", name: "test-runner", last_known_cwd: "/work/tests", last_known_cwd_display: "~/tests" },
      { host_id: "test-id", session_id: "known-id", name: "remembered", last_known_cwd: "/work" },
    ]);
    expect(saved.tabs).toMatchObject([{ host_id: "test-id", session_id: "known-id" }]);
    expect(saved.active_tab).toMatchObject({ host_id: "test-id", session_id: "known-id" });
    expect(api.createSession).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  it("lists only local sessions from the Local menu and restores that control on Escape", async () => {
    api.listSessions.mockResolvedValueOnce(discoveredSessions({ kind: "local" }));
    render(<TerminalPage />);
    const trigger = await screen.findByRole("button", { name: "Host actions for local" });
    fireEvent.click(trigger);
    expect(api.listSessions).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("menuitem", { name: "Add existing session" }));
    await screen.findByRole("checkbox", { name: /created-shell/ });
    expect(screen.getByRole("dialog", { name: "Add existing session — local" })).toBeTruthy();
    expect(api.listSessions).toHaveBeenCalledExactlyOnceWith({ kind: "local" });
    fireEvent.keyDown(document.activeElement!, { key: "Escape", code: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(trigger));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.updateWorkspace).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();

    // The global command must still start at the host chooser.
    fireEvent.click(sidebarAction("Add existing session"));
    expect(screen.getByRole("dialog", { name: "Add existing session — host" })).toBeTruthy();
    expect(api.listSessions).toHaveBeenCalledOnce();
  });

  it("verifies the chosen SSH host before listing and adds the session without changing tabs", async () => {
    const hosts = hostSnapshot();
    hosts.document.hosts[1].remote_info = remoteInfo;
    api.loadHosts.mockResolvedValue(hosts);
    let verify!: (identity: typeof remoteInfo) => void;
    api.probeSshHost.mockImplementationOnce(() => new Promise((resolve) => { verify = resolve; }));
    api.listSessions.mockImplementationOnce(async (target: ConnectionTarget) => discoveredSessions(target));
    render(<TerminalPage />);
    const menu = await openHostActions("unused");
    expect(api.probeSshHost).not.toHaveBeenCalled();
    fireEvent.click(within(menu).getByRole("menuitem", { name: "Add existing session" }));
    await waitFor(() => expect(api.probeSshHost).toHaveBeenCalledOnce());
    expect(api.probeSshHost.mock.calls[0][0]).toMatchObject({ host_id: "unused-id", remote_info: remoteInfo });
    expect(api.listSessions).not.toHaveBeenCalled();
    await act(async () => verify(remoteInfo));
    fireEvent.click(await screen.findByRole("checkbox", { name: /test-runner/ }));
    expect(api.listSessions).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      host_id: "unused-id", remote_info: remoteInfo,
    }));
    fireEvent.click(screen.getByRole("button", { name: "Add 1 session" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const saved = api.updateWorkspace.mock.lastCall![1] as WorkspaceDocument;
    expect(saved.sessions).toContainEqual(expect.objectContaining({ host_id: "unused-id", session_id: "known-id" }));
    expect(saved.active_tab).toMatchObject({ host_id: "test-id", session_id: "known-id" });
    expect(saved.tabs).toHaveLength(1);
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(api.createSession).not.toHaveBeenCalled();
  });

  it("retries a failed batch save after the workspace already contains the imported sessions", async () => {
    api.listSessions.mockResolvedValue(discoveredSessions({ kind: "local" }));
    render(<TerminalPage />);
    fireEvent.click(await findSidebarAction("Add existing session"));
    fireEvent.click(screen.getByRole("option", { name: "local" }));
    fireEvent.click(await screen.findByRole("checkbox", { name: /created-shell/ }));
    fireEvent.click(screen.getByRole("checkbox", { name: /test-runner/ }));
    api.updateWorkspace.mockRejectedValueOnce(new Error("disk full"));
    fireEvent.click(screen.getByRole("button", { name: "Add 2 sessions" }));

    const retry = await screen.findByRole("button", { name: "Retry save" });
    expect(within(screen.getByRole("dialog")).getByText(/disk full/)).toBeTruthy();
    expect(screen.getByRole("button", { name: / — created-shell$/, hidden: true })).toBeTruthy();
    expect(screen.getByRole("button", { name: / — test-runner$/, hidden: true })).toBeTruthy();
    expect(api.updateWorkspace).toHaveBeenCalledOnce();
    const attempted = api.updateWorkspace.mock.calls[0][1] as WorkspaceDocument;
    expect(attempted.sessions).toMatchObject([
      { host_id: "local", session_id: "created-id", last_known_cwd: "/work/app" },
      { host_id: "local", session_id: "known-id", last_known_cwd: "/work/tests" },
      { host_id: "test-id", session_id: "known-id", name: "remembered" },
    ]);
    fireEvent.click(retry);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(api.updateWorkspace).toHaveBeenCalledTimes(2);
    expect(api.updateWorkspace.mock.calls[1]).toEqual(api.updateWorkspace.mock.calls[0]);
    expect(api.listSessions).toHaveBeenCalledExactlyOnceWith({ kind: "local" });
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.createSession).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  it.each(["save", "scan"])("pins a projected host only on the first forward %s", async (action) => {
    const host_id = projectedHostId("only-in-ssh-config");
    const savedWorkspace = snapshot();
    savedWorkspace.document.sessions[0].host_id = host_id;
    savedWorkspace.document.tabs = [{ host_id, session_id: "known-id" }];
    savedWorkspace.document.active_tab = { host_id, session_id: "known-id" };
    api.loadWorkspace.mockResolvedValue(savedWorkspace);
    render(<TerminalPage />);
    await chooseHostAction("only-in-ssh-config", "Port forwarding for only-in-ssh-config");
    const panel = within(await screen.findByRole("dialog", { name: "Port forwarding" }));
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.listRemoteListeners).not.toHaveBeenCalled();
    if (action === "scan") {
      api.listRemoteListeners.mockResolvedValue({ listeners: [{ bind_address: "0.0.0.0", port: 80, protocol: "tcp" }], warnings: [] });
      fireEvent.click(panel.getByRole("button", { name: "Choose listener" }));
      fireEvent.click(await panel.findByRole("button", { name: /0\.0\.0\.0:80.*TCP/ }));
      expect(api.listRemoteListeners).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ host_id, remote_info: remoteInfo }));
      expect(api.probeSshHost).toHaveBeenCalledOnce();
    } else {
      fireEvent.change(panel.getByLabelText("Remote port"), { target: { value: "80" } });
    }
    fireEvent.change(panel.getByLabelText("Name"), { target: { value: "Web" } });
    fireEvent.change(panel.getByLabelText("Local port"), { target: { value: "8080" } });
    fireEvent.click(panel.getByRole("button", { name: "Save stopped" }));
    const start = await panel.findByRole("button", { name: "Start" });
    const saved = api.updateWorkspace.mock.calls.slice(-1)[0]![1] as WorkspaceDocument;
    expect(saved.host_identities).toContainEqual({ host_id, remote_info: remoteInfo });
    expect(saved.port_forwards).toMatchObject([{ host_id, name: "Web", local_port: 8080, remote_port: 80, enabled: false }]);
    expect(api.updateHosts).not.toHaveBeenCalled();
    expect(api.configurePortForward).not.toHaveBeenCalled();
    fireEvent.click(start);
    await panel.findByRole("button", { name: "Stop" });
    expect(api.configurePortForward).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ host_id, remote_info: remoteInfo }), saved.port_forwards![0], true,
    );
    expect(api.probeSshHost).toHaveBeenCalledOnce();
  });

  it("saves and starts a forward, observes a missing listener passively, then retries, stops and deletes it", async () => {
    render(<TerminalPage />);
    fireEvent.click(await screen.findByRole("button", { name: "Ports" }));
    const sidebar = within(await screen.findByRole("complementary", { name: "Port forwarding" }));
    fireEvent.click(await sidebar.findByText("New forward"));
    const panel = within(await screen.findByRole("dialog", { name: "Port forwarding" }));
    expect(panel.getByRole("combobox", { name: "SSH host" })).toHaveProperty("value", "test-id");
    fireEvent.change(panel.getByLabelText("Remote port"), { target: { value: "5432" } });
    fireEvent.change(panel.getByLabelText("Local port"), { target: { value: "15432" } });
    fireEvent.change(panel.getByLabelText("Name"), { target: { value: "Reports" } });
    fireEvent.click(panel.getByRole("button", { name: "Save and start" }));
    await panel.findByRole("button", { name: "Stop" });
    const latest = () => (api.updateWorkspace.mock.calls.slice(-1)[0]?.[1] as WorkspaceDocument)?.port_forwards;
    await waitFor(() => expect(latest()).toMatchObject([{
      name: "Reports", host_id: "test-id", local_port: 15432, remote_port: 5432, protocol: "tcp", enabled: true,
    }]));
    const rule = latest()![0];
    expect(api.configurePortForward).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ host_id: "test-id" }), { ...rule, enabled: false }, true,
    );
    fireEvent.click(panel.getByRole("button", { name: "Close" }));
    expect(await sidebar.findByRole("switch", { name: "Stop Reports", checked: true })).toBeTruthy();

    // The daemon now lists no listeners. This is a missing record, not a request to start it again.
    api.listPortForwards.mockClear();
    fireEvent.click(sidebar.getByRole("button", { name: "Refresh port forwarding" }));
    const missing = await sidebar.findByRole("button", { name: /Reports.*Not running/ });
    expect(sidebar.getByRole("switch", { name: "Stop Reports", checked: true })).toBeTruthy();
    expect(api.listPortForwards).toHaveBeenCalledWith(expect.objectContaining({ host_id: "test-id" }));
    expect(api.configurePortForward).toHaveBeenCalledOnce();
    fireEvent.click(missing);
    const retryPanel = within(await screen.findByRole("dialog", { name: "Port forwarding" }));
    fireEvent.click(await retryPanel.findByRole("button", { name: "Retry forward" }));
    await retryPanel.findByRole("button", { name: "Stop" });
    fireEvent.click(retryPanel.getByRole("button", { name: "Close" }));
    fireEvent.click(await sidebar.findByRole("switch", { name: "Stop Reports", checked: true }));
    await sidebar.findByRole("switch", { name: "Start Reports", checked: false });
    await waitFor(() => expect(latest()).toEqual([{ ...rule, enabled: false }]));
    fireEvent.click(sidebar.getByRole("button", { name: /Reports.*Stopped/ }));
    const details = within(await screen.findByRole("dialog", { name: "Port forwarding" }));
    fireEvent.click(details.getByRole("button", { name: "Delete Reports" }));
    fireEvent.click(details.getByRole("button", { name: "Delete" }));
    await details.findByRole("heading", { name: "New forward" });
    expect(latest()).toEqual([]);
    expect(api.configurePortForward.mock.calls.map(([, item, enabled]) => [item.forward_id, enabled])).toEqual([
      [rule.forward_id, true], [rule.forward_id, true], [rule.forward_id, false],
    ]);
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.listRemoteListeners).toHaveBeenCalledWith(expect.objectContaining({ host_id: "test-id" }), true);
  });

  it("refreshes a failed Tailscale route before passively observing only that host", async () => {
    const hosts = hostSnapshot();
    hosts.document.hosts[0].connection_methods[0].tailscale_node_id = tailscaleDevice.node_id;
    api.loadHosts.mockResolvedValue(hosts);
    const saved = snapshot();
    saved.document.sidebar_view = "ports";
    saved.document.port_forwards = [{
      host_id: "test-id", forward_id: "web", enabled: false, name: "Web",
      bind_address: "127.0.0.1", local_port: 8080, remote_host: "localhost", remote_port: 80,
    }];
    api.loadWorkspace.mockResolvedValue(saved);
    api.listTailscaleDevices.mockResolvedValueOnce({ devices: [], warnings: [], state: "error" })
      .mockResolvedValue({ devices: [tailscaleDevice], warnings: [], state: "available" });
    render(<TerminalPage />);
    const sidebar = within(await screen.findByRole("complementary", { name: "Port forwarding" }));
    const host = await sidebar.findByRole("button", { name: "test" });
    await waitFor(() => expect(host.getAttribute("aria-description")).toMatch(/list Tailscale devices/));
    expect(sidebar.queryByText(/list Tailscale devices/)).toBeNull();
    api.listPortForwards.mockClear();
    fireEvent.click(sidebar.getByRole("button", { name: "Refresh ports on test" }));
    await waitFor(() => expect(host.hasAttribute("aria-description")).toBe(false));
    expect(api.listTailscaleDevices).toHaveBeenCalledTimes(2);
    expect(api.listPortForwards).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      host_id: "test-id", hostname: tailscaleDevice.addresses[0],
    }));
    expect(api.configurePortForward).not.toHaveBeenCalled();
    expect(api.probeSshHost).not.toHaveBeenCalled();
  });

  it("restores only enabled forwards at startup and keeps a running rule if stop and delete fails", async () => {
    const saved = snapshot();
    const rule: WorkspacePortForward = {
      host_id: "test-id", forward_id: "reports", name: "Reports", enabled: true,
      bind_address: "127.0.0.1", local_port: 15432, remote_host: "localhost", remote_port: 5432,
    };
    const other = { ...rule, enabled: false, forward_id: "web", name: "Web", local_port: 8080, remote_port: 80 };
    saved.document.port_forwards = [rule, other];
    saved.document.sidebar_view = "ports";
    api.loadWorkspace.mockResolvedValue(saved);
    api.listPortForwards.mockImplementation(async (target: ConnectionTarget) =>
      target.kind === "ssh" && target.host_id === rule.host_id ? [{ forward: rule, state: "active", message: null }] : []);
    api.listRemoteListeners.mockResolvedValue({ listeners: [{ bind_address: "127.0.0.1", port: 5432 }], warnings: [] });
    render(<TerminalPage />);
    const sidebar = within(await screen.findByRole("complementary", { name: "Port forwarding" }));
    fireEvent.click(await sidebar.findByRole("button", { name: /Reports.*Forwarding/ }));
    const panel = within(await screen.findByRole("dialog", { name: "Port forwarding" }));
    expect(panel.getByRole("heading", { name: "Reports" })).toBeTruthy();
    expect(api.configurePortForward).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ host_id: rule.host_id }), rule, true);
    api.configurePortForward.mockRejectedValueOnce(new Error("Listener still in use"));
    fireEvent.click(panel.getByRole("button", { name: "Delete Reports" }));
    fireEvent.click(panel.getByRole("button", { name: "Stop and delete" }));
    expect(await panel.findByText("Listener still in use")).toBeTruthy();
    expect(panel.getByRole("heading", { name: "Reports" })).toBeTruthy();
    expect(api.updateWorkspace.mock.calls.every(([, doc]) => doc.port_forwards?.length === 2)).toBe(true);
    fireEvent.click(await panel.findByRole("button", { name: "Stop and delete" }));
    await panel.findByRole("heading", { name: "Web" });
    expect(api.updateWorkspace.mock.calls.slice(-1)[0]?.[1].port_forwards).toEqual([other]);
    expect(api.configurePortForward.mock.calls.map(([, item, enabled]) => [item.forward_id, enabled])).toEqual([
      [rule.forward_id, true], [rule.forward_id, false], [rule.forward_id, false],
    ]);
  });

  it("answers first-use SSH credentials and resumes the requested new shell", async () => {
    let showPrompt!: (prompt: SshPrompt) => void;
    let finish!: (identity: typeof remoteInfo) => void;
    api.probeSshHost.mockImplementationOnce((_target, _attempt, prompt) => {
      showPrompt = prompt;
      return new Promise((resolve) => { finish = resolve; });
    });
    api.createSession.mockImplementation(async (request: { target: ConnectionTarget }) => newSession(request.target));
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Host actions for test" });
    fireEvent.click(sidebarAction("New shell"));
    fireEvent.click(screen.getByRole("option", { name: "only-in-ssh-config" }));
    fireEvent.change(screen.getByLabelText("Working directory"), { target: { value: "/project/work" } });
    expect(api.probeSshHost).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Create shell" }));
    await waitFor(() => expect(api.probeSshHost).toHaveBeenCalledOnce());
    await act(async () => showPrompt({ prompt_id: "password", kind: "secret", message: "Password:" }));
    const input = screen.getByLabelText("SSH response");
    expect(input).toHaveProperty("type", "password");
    fireEvent.change(input, { target: { value: "test-only-secret" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect(api.respondSshPrompt).toHaveBeenCalledExactlyOnceWith(
      api.probeSshHost.mock.calls[0][1], "password", "test-only-secret",
    );
    expect(api.cancelSshProbe).not.toHaveBeenCalled();
    expect(api.createSession).not.toHaveBeenCalled();
    await act(async () => finish(remoteInfo));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(api.createSession).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      target: expect.objectContaining({ host_id: projectedHostId("only-in-ssh-config"), remote_info: remoteInfo }),
      working_directory: "/project/work",
    }));
    expect(attachment.connect).toHaveBeenCalledOnce();
    expect(api.updateHosts).not.toHaveBeenCalled();
    expect(api.listSessions).not.toHaveBeenCalled();
  });

  it.each([
    ["New shell", "save"],
    ["New shell", "refresh"],
    ["Add existing session", "save"],
    ["Add existing session", "refresh"],
  ])("does not continue %s when native close overlaps the verification %s", async (action, stage) => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    let finish!: () => void;
    if (stage === "save") {
      api.updateHosts.mockImplementationOnce((_revision: string | null, document: HostCatalogDocument) =>
        new Promise((resolve) => { finish = () => resolve({ revision: "verified-host", document }); }));
    } else {
      api.listPortForwards.mockImplementationOnce(() =>
        new Promise((resolve) => { finish = () => resolve([]); }));
    }
    api.createSession.mockImplementation(async (request: { target: ConnectionTarget }) => newSession(request.target));
    api.listSessions.mockImplementation(async () => ({ sessions: [], shell_states: {} }));
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Host actions for test" });
    await waitFor(() => expect(nativeWindow.onCloseRequested).toHaveBeenCalledOnce());
    fireEvent.click(sidebarAction(action));
    fireEvent.click(screen.getByRole("option", { name: "test" }));
    if (action === "New shell") fireEvent.click(screen.getByRole("button", { name: "Create shell" }));
    await waitFor(() => expect(stage === "save" ? api.updateHosts : api.listPortForwards).toHaveBeenCalledOnce());
    const preventDefault = vi.fn();
    let closing!: Promise<void>;
    act(() => { closing = nativeWindow.onCloseRequested.mock.calls[0][0]({ preventDefault }); });
    expect(preventDefault).toHaveBeenCalledOnce();
    await act(async () => {
      finish();
      await closing;
    });
    await screen.findByText("Workspace is closing.");
    expect(api.closeAttachmentWindow).toHaveBeenCalledOnce();
    expect(api.createSession).not.toHaveBeenCalled();
    expect(api.listSessions).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
    if (stage === "save") expect(api.listPortForwards).not.toHaveBeenCalled();
  });

  it.each(["Connect host", "New shell", "Add existing session"])("preserves verified batch SSH for %s when broker status is unsupported", async (action) => {
    const unsupported = {
      code: "ssh_broker_unsupported",
      message: "SSH connection status requires macOS or Linux.",
    };
    api.sshConnectionStatus.mockRejectedValue(unsupported);
    api.listPortForwards.mockRejectedValue(unsupported);
    api.createSession.mockImplementation(async (request: { target: ConnectionTarget }) => newSession(request.target));
    api.listSessions.mockResolvedValue({ sessions: [], shell_states: {} });
    const known = restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0];
    api.inspectKnownSessions.mockResolvedValue([{
      session_id: known.session_id,
      session: { ...known, status: "running" },
      shell_state: null,
      error: null,
    }]);
    render(<TerminalPage />);
    const connect = await screen.findByRole("button", { name: "Connect host" });
    if (action === "Connect host") {
      fireEvent.click(connect);
    } else {
      fireEvent.click(sidebarAction(action));
      fireEvent.click(screen.getByRole("option", { name: "test" }));
    }
    if (action === "New shell") fireEvent.click(screen.getByRole("button", { name: "Create shell" }));

    if (action === "Add existing session") {
      await waitFor(() => expect(api.listSessions).toHaveBeenCalledOnce());
    } else {
      await waitFor(() => expect(attachment.connect).toHaveBeenCalledOnce());
      expect(api.createSession).toHaveBeenCalledTimes(action === "New shell" ? 1 : 0);
    }
    expect(api.probeSshHost).toHaveBeenCalledOnce();
    expect(screen.queryByRole("dialog", { name: "Could not connect" })).toBeNull();
  });

  it("does not bypass a failed live status check when the broker is supported", async () => {
    api.sshConnectionStatus.mockRejectedValue({ code: "ctld_protocol_error", message: "ctld status failed" });
    render(<TerminalPage />);
    fireEvent.click(await screen.findByRole("button", { name: "Connect host" }));
    await screen.findByRole("dialog", { name: "Could not connect" });
    expect(screen.getByText("ctld status failed")).toBeTruthy();
    expect(api.probeSshHost).toHaveBeenCalledOnce();
    expect(api.updateHosts).not.toHaveBeenCalled();
    expect(api.updateWorkspace).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  it("retains the directory after cancelled authentication and ignores late completion", async () => {
    let showPrompt!: (prompt: SshPrompt) => void;
    let finish!: (identity: typeof remoteInfo) => void;
    api.probeSshHost.mockImplementationOnce((_target, _attempt, prompt) => {
      showPrompt = prompt;
      return new Promise((resolve) => { finish = resolve; });
    });
    api.createSession.mockImplementation(async (request: { target: ConnectionTarget }) => newSession(request.target));
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Host actions for test" });
    fireEvent.click(sidebarAction("New shell"));
    fireEvent.click(screen.getByRole("option", { name: "only-in-ssh-config" }));
    fireEvent.change(screen.getByLabelText("Working directory"), { target: { value: "/keep/this-draft" } });
    fireEvent.click(screen.getByRole("button", { name: "Create shell" }));
    await waitFor(() => expect(api.probeSshHost).toHaveBeenCalledOnce());
    fireEvent.click(screen.getByRole("button", { name: "Cancel quick input" }));
    expect(await screen.findByLabelText("Working directory")).toHaveProperty("value", "/keep/this-draft");
    expect(api.cancelSshProbe).toHaveBeenCalledExactlyOnceWith(api.probeSshHost.mock.calls[0][1]);
    await act(async () => {
      showPrompt({ prompt_id: "late", kind: "secret", message: "Stale password request" });
      finish(remoteInfo);
    });
    expect(screen.queryByLabelText("SSH response")).toBeNull();
    expect(api.createSession).not.toHaveBeenCalled();
    expect(api.updateWorkspace).not.toHaveBeenCalled();
    expect(api.updateHosts).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Create shell" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(api.probeSshHost).toHaveBeenCalledTimes(2);
    expect(api.createSession).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ working_directory: "/keep/this-draft" }));
  });

  it("returns to host selection after cancelled discovery authentication without listing sessions", async () => {
    let showPrompt!: (prompt: SshPrompt) => void;
    let finish!: (identity: typeof remoteInfo) => void;
    api.probeSshHost.mockImplementationOnce((_target, _attempt, prompt) => {
      showPrompt = prompt;
      return new Promise((resolve) => { finish = resolve; });
    });
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Host actions for test" });
    fireEvent.click(sidebarAction("Add existing session"));
    fireEvent.click(screen.getByRole("option", { name: "only-in-ssh-config" }));
    await waitFor(() => expect(api.probeSshHost).toHaveBeenCalledOnce());
    await act(async () => showPrompt({ prompt_id: "password", kind: "secret", message: "Password:" }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel quick input" }));
    await screen.findByRole("dialog", { name: "Add existing session — host" });
    await act(async () => {
      showPrompt({ prompt_id: "late", kind: "secret", message: "Stale password request" });
      finish(remoteInfo);
    });
    expect(screen.getByRole("option", { name: "only-in-ssh-config" })).toBeTruthy();
    expect(screen.queryByLabelText("SSH response")).toBeNull();
    expect(api.listSessions).not.toHaveBeenCalled();
    expect(api.createSession).not.toHaveBeenCalled();
    expect(api.updateWorkspace).not.toHaveBeenCalled();
    expect(api.updateHosts).not.toHaveBeenCalled();
  });

  it.each(["New shell", "Add existing session"])("reconnects a saved pinned host before %s", async (action) => {
    const catalog = hostSnapshot();
    catalog.document.hosts[0].remote_info = remoteInfo;
    api.loadHosts.mockResolvedValue(catalog);
    let finish!: (identity: typeof remoteInfo) => void;
    api.probeSshHost.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    api.createSession.mockImplementation(async (request: { target: ConnectionTarget }) => newSession(request.target));
    api.listSessions.mockImplementation(async (target: ConnectionTarget) => ({ sessions: [newSession(target)], shell_states: {} }));
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Host actions for test" });
    expect(api.probeSshHost).not.toHaveBeenCalled();
    fireEvent.click(sidebarAction(action));
    fireEvent.click(screen.getByRole("option", { name: "test" }));
    if (action === "New shell") {
      expect(api.probeSshHost).not.toHaveBeenCalled();
      fireEvent.click(screen.getByRole("button", { name: "Create shell" }));
    }
    await waitFor(() => expect(api.probeSshHost).toHaveBeenCalledOnce());
    const target = {
      kind: "ssh", destination: "test", host_id: "test-id", host_name: "test", method_id: "default", remote_info: remoteInfo,
    };
    expect(api.probeSshHost).toHaveBeenCalledExactlyOnceWith(target, expect.any(String), expect.any(Function));
    expect(api.createSession).not.toHaveBeenCalled();
    expect(api.listSessions).not.toHaveBeenCalled();
    await act(async () => finish(remoteInfo));
    if (action === "New shell") {
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      expect(api.createSession).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ target }));
    } else {
      fireEvent.click(await screen.findByRole("checkbox", { name: /created-shell/ }));
      fireEvent.click(screen.getByRole("button", { name: "Add 1 session" }));
      await waitFor(() => expect(api.updateWorkspace.mock.calls.some(([, saved]) =>
        saved.sessions.some((session: { session_id: string }) => session.session_id === "created-id"))).toBe(true));
      expect(api.listSessions).toHaveBeenCalledExactlyOnceWith(target);
      expect(api.createSession).not.toHaveBeenCalled();
      expect(attachment.connect).not.toHaveBeenCalled();
    }
    expect(api.probeSshHost).toHaveBeenCalledOnce();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
  });

  it("saves a customized SSH config projection while preserving its remembered session references", async () => {
    const host_id = projectedHostId("only-in-ssh-config");
    const saved = snapshot();
    saved.document.sessions[0].host_id = host_id;
    saved.document.tabs = [{ host_id, session_id: "known-id" }];
    saved.document.active_tab = { host_id, session_id: "known-id" };
    api.loadWorkspace.mockResolvedValue(saved);
    render(<TerminalPage />);
    await chooseHostAction("only-in-ssh-config", "Host settings for only-in-ssh-config");
    fireEvent.change(screen.getByLabelText("Host name"), { target: { value: "Office machine" } });
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getByRole("button", { name: "Host actions for Office machine" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Host actions for only-in-ssh-config" })).toBeNull();
    expect(api.updateHosts).toHaveBeenCalledOnce();
    const catalog = api.updateHosts.mock.calls[0][1] as HostCatalogDocument;
    expect(catalog.hosts).toHaveLength(3);
    expect(catalog.hosts[2]).toMatchObject({
      host_id, name: "Office machine", preferred_method_id: "ssh_config",
      connection_methods: [{ method_id: "ssh_config", ssh_config_alias: "only-in-ssh-config", target: { kind: "ssh", destination: "only-in-ssh-config" } }],
    });
    const document = api.updateWorkspace.mock.calls.slice(-1)[0][1] as WorkspaceDocument;
    expect(document.sessions).toEqual(saved.document.sessions);
    expect(document.active_tab).toEqual({ kind: "session", host_id, session_id: "known-id" });
    expect(document.hosts).toBeUndefined();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  it("adds an address, name, and credentials before saving the host without merging another remote environment", async () => {
    const saved = snapshot();
    const catalog = hostSnapshot();
    catalog.document.hosts[0].remote_info = remoteInfo;
    api.loadHosts.mockResolvedValue(catalog);
    render(<TerminalPage />);
    fireEvent.click(await findSidebarAction("Add host"));
    fireEvent.change(screen.getByLabelText("SSH host"), { target: { value: "deploy@build.example:2222" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    fireEvent.change(screen.getByLabelText("Host name"), {
      target: { value: "Build server at home" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect(screen.queryByLabelText("Method name")).toBeNull();
    fireEvent.click(screen.getByRole("option", { name: /Direct/ }));
    fireEvent.click(screen.getByRole("option", { name: /SSH config \/ agent/ }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getByRole("button", { name: "Host actions for Build server at home" })).toBeTruthy();

    const persisted = api.updateWorkspace.mock.calls.slice(-1)[0]![1] as WorkspaceDocument;
    const hosts = api.updateHosts.mock.calls.slice(-1)[0]![1] as HostCatalogDocument;
    const host = hosts.hosts[2];
    expect(hosts.hosts).toHaveLength(3);
    expect(host).toMatchObject({ name: "Build server at home", remote_info: remoteInfo });
    expect(host.host_id).not.toBe("test-id");
    expect(host.connection_methods).toEqual([{
      method_id: expect.any(String), name: "SSH",
      target: { kind: "ssh", destination: "build.example", hostname: "build.example", user: "deploy", port: 2222 },
    }]);
    expect(host.preferred_method_id).toBe(host.connection_methods[0].method_id);
    expect(hosts.hosts[0]).toEqual(catalog.document.hosts[0]);
    expect(persisted.hosts).toBeUndefined();
    expect(persisted.sessions).toEqual(saved.document.sessions);
    expect(persisted.active_tab).toEqual({ kind: "session", host_id: "test-id", session_id: "known-id" });
    expect(api.probeSshHost).toHaveBeenCalledOnce();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it("saves a selected VPN by ID and reuses it for the host's next connection", async () => {
    api.loadVpnConnections.mockResolvedValue({ revision: "vpn-one", connections: [{
      connection_id: "office-vpn", name: "Office VPN", url: "https://vpn.example.test",
      username: "vpn-user", has_password: true, auth_method: null, target_ip: null,
    }] });
    api.vpnStatus.mockResolvedValue({ supports_multiple: true, connections: [{
      vpn_id: "office-vpn", connection_id: "office-vpn", state: "connected", running: true,
      endpoint: "socks5h://127.0.0.1:49152", container_name: "vpn-fixture",
      vpn_url: "https://vpn.example.test", username: "vpn-user",
    }] });
    api.createSession.mockImplementation(async (request: { target: ConnectionTarget }) => newSession(request.target));
    render(<TerminalPage />);
    fireEvent.click(await findSidebarAction("Add host"));
    fireEvent.change(screen.getByLabelText("SSH host"), { target: { value: "deploy@build.example.test" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    fireEvent.change(screen.getByLabelText("Host name"), { target: { value: "Office builder" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    fireEvent.click(await screen.findByRole("option", { name: /Office VPN/ }));
    expect(api.probeSshHost).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("option", { name: /SSH config \/ agent/ }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    const catalog = api.updateHosts.mock.calls.slice(-1)[0][1] as HostCatalogDocument;
    const host = catalog.hosts.find((host) => host.name === "Office builder")!;
    expect(host.connection_methods[0].target).toEqual({
      kind: "ssh", destination: "build.example.test", hostname: "build.example.test",
      user: "deploy", vpn_connection_id: "office-vpn",
    });
    expect(api.probeSshHost.mock.calls[0][0]).toMatchObject({ vpn_connection_id: "office-vpn" });
    expect(JSON.stringify(host)).not.toContain("49152");
    expect(JSON.stringify(host)).not.toContain("vpn-user");
    expect(api.connectVpn).not.toHaveBeenCalled();

    fireEvent.click(sidebarAction("New shell"));
    fireEvent.click(screen.getByRole("option", { name: /Office builder/ }));
    fireEvent.click(screen.getByRole("button", { name: "Create shell" }));
    await waitFor(() => expect(api.createSession).toHaveBeenCalledOnce());
    expect(api.createSession.mock.calls[0][0].target).toMatchObject({
      host_id: host.host_id, vpn_connection_id: "office-vpn",
    });
  });

  it("resolves a saved SOCKS5 gateway when adding a host and persists its reference", async () => {
    const catalog = hostSnapshot();
    catalog.document.ssh_gateways = [{
      gateway_id: "office-proxy", name: "Office proxy", kind: "socks5",
      destination: "127.0.0.1", hostname: "127.0.0.1", port: 1080,
    }];
    api.loadHosts.mockResolvedValue(catalog);
    render(<TerminalPage />);
    fireEvent.click(await findSidebarAction("Add host"));
    fireEvent.change(screen.getByLabelText("SSH host"), { target: { value: "build.example.test" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    fireEvent.click(screen.getByRole("option", { name: /Office proxy/ }));
    fireEvent.click(screen.getByRole("option", { name: /SSH config \/ agent/ }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(api.probeSshHost.mock.calls[0][0]).toMatchObject({
      gateways: [{ kind: "socks5", destination: "127.0.0.1", hostname: "127.0.0.1", port: 1080 }],
    });
    const saved = api.updateHosts.mock.calls.slice(-1)[0][1] as HostCatalogDocument;
    expect(saved.hosts[2].connection_methods[0].target.gateway_route).toEqual([
      { gateway_id: "office-proxy", mode: "automatic" },
    ]);
    expect(saved.hosts[2].connection_methods[0].target.gateways).toBeUndefined();
    expect(saved.hosts[2].connection_methods[0].target.vpn_connection_id).toBeUndefined();
  });

  it.each([
    ["New shell", null],
    ["Add existing session", null],
    ["New shell", "/keys/office"],
    ["Add existing session", "/keys/office"],
  ] as const)("keeps a projected method usable immediately after Add host saves its name for %s (identity: %s)", async (action, identity_file) => {
    const host_id = projectedHostId("only-in-ssh-config");
    const saved = snapshot();
    saved.document.sessions[0].host_id = host_id;
    saved.document.tabs = [{ host_id, session_id: "known-id" }];
    saved.document.active_tab = { host_id, session_id: "known-id" };
    saved.document.host_identities = [{ host_id, remote_info: { ...remoteInfo, agent_version: "older" } }];
    api.loadWorkspace.mockResolvedValue(saved);
    api.createSession.mockImplementation(async (request: { target: ConnectionTarget }) => newSession(request.target));
    api.listSessions.mockImplementation(async (target: ConnectionTarget) => ({ sessions: [newSession(target)], shell_states: {} }));
    render(<TerminalPage />);
    fireEvent.click(await findSidebarAction("Add host"));
    fireEvent.click(screen.getByRole("option", { name: "only-in-ssh-config" }));
    fireEvent.change(screen.getByLabelText("Host name"), { target: { value: "Office machine" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    fireEvent.click(screen.getByRole("option", { name: /Direct/ }));
    if (identity_file) {
      fireEvent.click(screen.getByRole("option", { name: /Identity file/ }));
      fireEvent.change(screen.getByRole("combobox", { name: "Identity file" }), { target: { value: identity_file } });
      fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    } else {
      fireEvent.click(screen.getByRole("option", { name: /SSH config \/ agent/ }));
    }
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    const catalog = api.updateHosts.mock.calls.slice(-1)[0][1] as HostCatalogDocument;
    expect(catalog.hosts.find((host) => host.host_id === host_id)).toMatchObject({
      name: "Office machine", preferred_method_id: "ssh_config", remote_info: remoteInfo,
      connection_methods: [{ method_id: "ssh_config", ssh_config_alias: "only-in-ssh-config", target: {
        kind: "ssh", destination: "only-in-ssh-config", ...(identity_file ? { identity_file } : {}),
      } }],
    });
    const document = api.updateWorkspace.mock.calls.slice(-1)[0][1] as WorkspaceDocument;
    expect(document.sessions).toEqual(saved.document.sessions);
    expect(document.active_tab).toEqual({ kind: "session", host_id, session_id: "known-id" });
    expect(attachment.connect).not.toHaveBeenCalled();
    api.probeSshHost.mockClear();

    fireEvent.click(sidebarAction(action));
    fireEvent.click(screen.getByRole("option", { name: "Office machine" }));
    if (action === "New shell") fireEvent.click(screen.getByRole("button", { name: "Create shell" }));
    const target = {
      kind: "ssh", destination: "only-in-ssh-config", host_id,
      ssh_config_alias: "only-in-ssh-config",
      host_name: "Office machine", method_id: "ssh_config", remote_info: remoteInfo,
      ...(identity_file ? { identity_file } : {}),
    };
    if (action === "New shell") {
      await waitFor(() => expect(api.createSession).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ target })));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    } else {
      fireEvent.click(await screen.findByRole("checkbox", { name: /created-shell/ }));
      fireEvent.click(screen.getByRole("button", { name: "Add 1 session" }));
      await waitFor(() => expect(api.updateWorkspace.mock.calls.some(([, saved]) =>
        saved.sessions.some((session: { session_id: string }) => session.session_id === "created-id"))).toBe(true));
      expect(api.listSessions).toHaveBeenCalledExactlyOnceWith(target);
    }
    expect(api.probeSshHost).toHaveBeenCalledExactlyOnceWith(target, expect.any(String), expect.any(Function));
    expect(screen.queryByText("This connection method is no longer saved on the host.")).toBeNull();
  });

  it.each([
    ["removed", "New shell"],
    ["removed", "Add existing session"],
    ["edited", "New shell"],
    ["edited", "Add existing session"],
  ] as const)("uses the current saved method for %s runtime routes before %s", async (change, action) => {
    const catalog = hostSnapshot();
    catalog.document.hosts[0].remote_info = remoteInfo;
    catalog.document.hosts[0].connection_methods.push({
      method_id: "backup", name: "Backup", target: { kind: "ssh", destination: "backup.example" },
    });
    api.loadHosts.mockResolvedValue(catalog);
    const known = restoreWorkspace(snapshot().document, catalog.document).sessions[0];
    Object.assign(attachment.state, { phase: "attached", session: known } satisfies Partial<AttachmentViewState>);
    api.createSession.mockImplementation(async (request: { target: ConnectionTarget }) => newSession(request.target));
    api.listSessions.mockImplementation(async (target: ConnectionTarget) => ({ sessions: [newSession(target)], shell_states: {} }));
    render(<TerminalPage />);
    await chooseHostAction("test", "Host settings for test");
    const method = within(screen.getByRole("region", { name: "SSH" }));
    if (change === "removed") {
      fireEvent.click(method.getByRole("button", { name: "Remove" }));
      fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
    } else {
      fireEvent.click(method.getByRole("button", { name: "Edit connection" }));
      fireEvent.change(screen.getByLabelText("SSH host or config alias"), { target: { value: "changed.example" } });
      fireEvent.click(screen.getByRole("button", { name: "Verify and save" }));
      const settings = await screen.findByRole("dialog", { name: "Host settings · test" });
      fireEvent.click(within(settings).getAllByRole("button", { name: "Cancel" })[0]);
    }
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(attachment.state.session).toBe(known);
    expect(known.target).toMatchObject({ destination: "test", method_id: "default" });
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(attachment.detach).not.toHaveBeenCalled();
    api.probeSshHost.mockClear();

    fireEvent.click(sidebarAction(action));
    fireEvent.click(screen.getByRole("option", { name: "test" }));
    if (action === "New shell") fireEvent.click(screen.getByRole("button", { name: "Create shell" }));
    if (change === "edited") {
      expect(api.probeSshHost).not.toHaveBeenCalled();
      fireEvent.click(screen.getByRole("option", { name: /^SSH/ }));
    }
    const target = {
      kind: "ssh", host_id: "test-id", host_name: "test", remote_info: remoteInfo,
      ...(change === "removed"
        ? { method_id: "backup", destination: "backup.example" }
        : { method_id: "default", destination: "changed.example", hostname: "changed.example" }),
    };
    if (action === "New shell") {
      await waitFor(() => expect(api.createSession).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ target })));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    } else {
      await screen.findByRole("checkbox", { name: /created-shell/ });
      expect(api.listSessions).toHaveBeenCalledExactlyOnceWith(target);
    }
    expect(api.probeSshHost).toHaveBeenCalledExactlyOnceWith(target, expect.any(String), expect.any(Function));
  });

  it("adds a connection without touching the active session, then explicitly switches through the saved method", async () => {
    const saved = snapshot();
    const catalog = hostSnapshot();
    catalog.document.hosts[0].remote_info = remoteInfo;
    api.loadHosts.mockResolvedValue(catalog);
    saved.document.port_forwards = [{
      host_id: "test-id", forward_id: "web", name: "Web", enabled: true,
      bind_address: "127.0.0.1", local_port: 8080, remote_host: "127.0.0.1", remote_port: 80,
    }];
    api.loadWorkspace.mockResolvedValue(saved);
    const known = restoreWorkspace(saved.document, catalog.document).sessions[0];
    api.inspectKnownSessions.mockImplementation(async (target: ConnectionTarget) => [{
      session_id: known.session_id,
      session: { ...known, target, status: "running", next_sequence: "42" },
      shell_state: null, error: null,
    }]);
    Object.assign(attachment.state, { phase: "attached", session: known } satisfies Partial<AttachmentViewState>);
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Host actions for test" });
    await waitFor(() => expect(api.listPortForwards).toHaveBeenCalledOnce());
    api.configurePortForward.mockClear();
    api.listPortForwards.mockClear();
    await chooseHostAction("test", "Host settings for test");
    fireEvent.click(screen.getByRole("button", { name: "Add connection" }));
    fireEvent.change(screen.getByLabelText("Method name"), { target: { value: "VPN" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    fireEvent.change(screen.getByLabelText("SSH host or config alias"), {
      target: { value: "only-in-ssh-config" },
    });
    expect(screen.getByRole("checkbox", { name: "Use SSH-config master" })).toHaveProperty("checked", true);
    fireEvent.click(screen.getByRole("checkbox", { name: "Use SSH-config master" }));
    fireEvent.click(screen.getByRole("button", { name: "Verify and save" }));
    const settings = await screen.findByRole("dialog", { name: "Host settings · test" });
    expect(api.probeSshHost).toHaveBeenCalledOnce();
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(attachment.detach).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
    expect(api.configurePortForward).not.toHaveBeenCalled();

    const persisted = api.updateWorkspace.mock.calls.slice(-1)[0]![1] as WorkspaceDocument;
    const hosts = api.updateHosts.mock.calls.slice(-1)[0]![1] as HostCatalogDocument;
    const host = hosts.hosts[0];
    expect(hosts.hosts).toHaveLength(2);
    expect(host).toMatchObject({ host_id: "test-id", name: "test", preferred_method_id: "default", remote_info: remoteInfo });
    expect(host.connection_methods).toEqual([
      { method_id: "default", name: "SSH", target: { kind: "ssh", destination: "test" } },
      { method_id: expect.any(String), name: "VPN", ssh_config_alias: "only-in-ssh-config", use_ssh_config_master: false,
        target: { kind: "ssh", destination: "only-in-ssh-config" } },
    ]);
    expect(persisted.sessions).toEqual(saved.document.sessions);
    expect(persisted.active_tab).toEqual({ kind: "session", host_id: "test-id", session_id: "known-id" });
    expect(persisted.port_forwards).toEqual(saved.document.port_forwards);

    fireEvent.click(within(within(settings).getByRole("region", { name: "VPN" })).getByRole("button", { name: "Connect using" }));
    await waitFor(() => expect(attachment.connect).toHaveBeenCalledOnce());
    const expected = {
      kind: "ssh", host_id: "test-id", host_name: "test", method_id: host.connection_methods[1].method_id,
      destination: "only-in-ssh-config", ssh_config_alias: "only-in-ssh-config", use_ssh_config_master: false, remote_info: remoteInfo,
    };
    expect(attachment.connect.mock.calls[0][0]).toMatchObject({ target: expected, session_id: "known-id" });
    expect(api.inspectKnownSessions).toHaveBeenCalledExactlyOnceWith(expected, ["known-id"]);
    expect(api.configurePortForward.mock.calls).toEqual([
      [expected, saved.document.port_forwards[0], true],
    ]);
    expect(api.listPortForwards).toHaveBeenCalledExactlyOnceWith(expected);
    const reloaded = restoreWorkspace(api.updateWorkspace.mock.calls.slice(-1)[0]![1] as WorkspaceDocument, hosts);
    expect(reloaded.hosts[1].preferred_method_id).toBe("default");
    expect(reloaded.sessions[0].session_id).toBe("known-id");
    expect(reloaded.hosts[1].connection_methods[1].use_ssh_config_master).toBe(false);
  });

  it("uses the preferred endpoint for a blank new connection without copying its route or changing the active session", async () => {
    const saved = snapshot();
    const catalog = hostSnapshot();
    const preferred = {
      method_id: "preferred", name: "Office", ssh_config_alias: "office-build", use_ssh_config_master: false,
      target: {
        kind: "ssh" as const, destination: "office-build", hostname: "preferred.example", user: "deploy", port: 2222,
        identity_file: "~/.ssh/deploy", gateway_route: [
          { gateway_id: "office-jump", mode: "automatic" as const }, { vpn_connection_id: "office-vpn" },
        ],
      },
    };
    catalog.document.hosts[0].remote_info = remoteInfo;
    catalog.document.hosts[0].connection_methods.push(preferred);
    catalog.document.hosts[0].preferred_method_id = preferred.method_id;
    catalog.document.ssh_gateways = [{ gateway_id: "office-jump", name: "Office jump", destination: "jump.example" }];
    api.loadHosts.mockResolvedValue(catalog);
    api.loadWorkspace.mockResolvedValue(saved);
    const known = restoreWorkspace(saved.document, hostSnapshot().document).sessions[0];
    Object.assign(attachment.state, { phase: "attached", session: known } satisfies Partial<AttachmentViewState>);
    render(<TerminalPage />);
    await chooseHostAction("test", "Host settings for test");
    fireEvent.click(screen.getByRole("button", { name: "Add connection" }));
    fireEvent.change(screen.getByLabelText("Method name"), { target: { value: "Direct" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    const address = screen.getByLabelText("SSH host or config alias");
    expect(address).toHaveProperty("value", "");
    expect(address.getAttribute("placeholder")).toContain("preferred.example");
    fireEvent.change(address, { target: { value: "   " } });
    fireEvent.click(screen.getByRole("button", { name: "Verify and save" }));
    await screen.findByRole("dialog", { name: "Host settings · test" });

    expect(api.probeSshHost).toHaveBeenCalledOnce();
    const probed = api.probeSshHost.mock.calls[0][0] as ConnectionTarget;
    expect(probed).toMatchObject({
      kind: "ssh", host_id: "test-id", destination: "office-build", hostname: "preferred.example", user: "deploy", port: 2222,
      identity_file: "~/.ssh/deploy", ssh_config_alias: "office-build", use_ssh_config_master: false, remote_info: remoteInfo,
    });
    expect(probed.kind === "ssh" ? probed.gateway_route ?? [] : null).toEqual([]);
    expect(probed.kind === "ssh" ? probed.gateways ?? [] : null).toEqual([]);
    expect(probed).not.toHaveProperty("vpn_connection_id");
    const host = (api.updateHosts.mock.calls.slice(-1)[0][1] as HostCatalogDocument).hosts[0];
    expect(host.preferred_method_id).toBe("preferred");
    expect(host.connection_methods).toEqual([
      catalog.document.hosts[0].connection_methods[0], preferred,
      {
        method_id: expect.any(String), name: "Direct", ssh_config_alias: "office-build", use_ssh_config_master: false,
        target: { kind: "ssh", destination: "office-build", hostname: "preferred.example", user: "deploy", port: 2222,
          identity_file: "~/.ssh/deploy" },
      },
    ]);
    const persisted = api.updateWorkspace.mock.calls.slice(-1)[0][1] as WorkspaceDocument;
    expect(persisted.sessions).toEqual(saved.document.sessions);
    expect(persisted.active_tab).toEqual({ kind: "session", host_id: "test-id", session_id: "known-id" });
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it("retries a failed new-host save without adding duplicate hosts", async () => {
    render(<TerminalPage />);
    fireEvent.click(await findSidebarAction("Add host"));
    fireEvent.change(screen.getByLabelText("SSH host"), { target: { value: "build.example" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    fireEvent.change(screen.getByLabelText("Host name"), { target: { value: "Build machine" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    api.updateHosts.mockRejectedValueOnce(new Error("disk full"));
    fireEvent.click(screen.getByRole("option", { name: /Direct/ }));
    fireEvent.click(screen.getByRole("option", { name: /SSH config \/ agent/ }));
    await screen.findByRole("dialog", { name: "Could not save host" });
    expect(screen.queryByRole("button", { name: "Host actions for Build machine" })).toBeNull();
    fireEvent.click(screen.getByRole("option", { name: "Retry saving host" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getByRole("button", { name: "Host actions for Build machine" })).toBeTruthy();
    const document = api.updateHosts.mock.calls.slice(-1)[0][1] as HostCatalogDocument;
    expect(document.hosts).toHaveLength(3);
    const added = document.hosts.filter((host) => host.name === "Build machine");
    expect(added).toHaveLength(1);
    expect(api.probeSshHost).toHaveBeenCalledOnce();
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  it("retries a failed method save without retaining the failed method in workspace state", async () => {
    render(<TerminalPage />);
    await chooseHostAction("test", "Host settings for test");
    fireEvent.click(screen.getByRole("button", { name: "Add connection" }));
    fireEvent.change(screen.getByLabelText("Method name"), { target: { value: "VPN" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    fireEvent.change(screen.getByLabelText("SSH host or config alias"), { target: { value: "vpn.example" } });
    api.updateHosts.mockRejectedValueOnce(new Error("disk full"));
    fireEvent.click(screen.getByRole("button", { name: "Verify and save" }));
    await screen.findByRole("dialog", { name: "Could not connect" });
    fireEvent.click(screen.getByRole("option", { name: "Retry" }));
    await screen.findByRole("dialog", { name: "Host settings · test" });
    const document = api.updateHosts.mock.calls.slice(-1)[0][1] as HostCatalogDocument;
    const host = document.hosts[0];
    expect(document.hosts).toHaveLength(2);
    expect(host.connection_methods).toHaveLength(2);
    expect(host.connection_methods.filter((method) => method.name === "VPN")).toHaveLength(1);
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  it("opens component updates for the saved Windows method from Host settings", async () => {
    const catalog = hostSnapshot();
    const method = catalog.document.hosts[0].connection_methods[0];
    method.target = { ...method.target, remote_platform: "windows", port: 2022 };
    const pin = { remote_id: "saved-account", agent_version: "test" };
    catalog.document.hosts[0].remote_info = pin;
    api.loadHosts.mockResolvedValue(catalog);
    api.updateComponents.mockResolvedValueOnce([{ host_index: 0, state: "failed", result: null, error: "SSH account identity changed." }]);
    render(<TerminalPage />);
    await chooseHostAction("test", "Host settings for test");
    fireEvent.click(screen.getByRole("button", { name: "Update components…" }));
    const dialog = await screen.findByRole("dialog", { name: "Update components" });
    expect(within(dialog).getByRole("checkbox", { name: "test" })).toHaveProperty("checked", true);
    fireEvent.click(within(dialog).getByRole("button", { name: "Update" }));
    await within(dialog).findByText("SSH account identity changed.");
    expect(api.updateComponents.mock.calls[0][0].targets).toMatchObject([{
      ...method.target, host_id: "test-id", method_id: method.method_id, remote_info: pin,
    }]);
  });

  it("keeps host settings draft retryable after a failed save", async () => {
    render(<TerminalPage />);
    await chooseHostAction("test", "Host settings for test");
    fireEvent.change(screen.getByLabelText("Host name"), { target: { value: "Build machine" } });
    api.updateHosts.mockRejectedValueOnce(new Error("disk full"));
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Save changes" })).toHaveProperty("disabled", false));
    expect(screen.getByRole("dialog", { name: "Host settings · test" })).toBeTruthy();
    expect(screen.getByLabelText("Host name")).toHaveProperty("value", "Build machine");
    expect(screen.getByRole("button", { name: "Host actions for test" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getByRole("button", { name: "Host actions for Build machine" })).toBeTruthy();
    expect(api.updateHosts.mock.calls.slice(-1)[0][1].hosts[0].name).toBe("Build machine");
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  it.each([true, false])("defaults the method picker to the preferred connection without changing it (choose preferred: %s)", async (preferred) => {
    const saved = snapshot().document;
    const catalog = hostSnapshot();
    catalog.document.hosts[0].remote_info = remoteInfo;
    catalog.document.hosts[0].connection_methods.push({
      method_id: "vpn", name: "VPN", target: { kind: "ssh", destination: "vpn.example" },
    });
    api.loadWorkspace.mockResolvedValue({ revision: "one", document: saved });
    api.loadHosts.mockResolvedValue(catalog);
    const known = restoreWorkspace(saved, catalog.document).sessions[0];
    Object.assign(attachment.state, { phase: "attached", session: known } satisfies Partial<AttachmentViewState>);
    api.inspectKnownSessions.mockImplementation(async (target: ConnectionTarget) => [{
      session_id: known.session_id,
      session: { ...known, target, status: "running" }, shell_state: null, error: null,
    }]);
    render(<TerminalPage />);
    await chooseHostAction("test", "Host settings for test");
    fireEvent.change(screen.getByLabelText("Host name"), { target: { value: "Build server" } });
    fireEvent.click(within(screen.getByRole("region", { name: "VPN" })).getByRole("button", { name: "Make preferred" }));
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getByRole("button", { name: "Host actions for Build server" })).toBeTruthy();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(attachment.detach).not.toHaveBeenCalled();
    const persisted = api.updateWorkspace.mock.calls.slice(-1)[0]![1] as WorkspaceDocument;
    expect(api.updateHosts.mock.calls.slice(-1)[0][1].hosts[0]).toMatchObject({ host_id: "test-id", name: "Build server", preferred_method_id: "vpn" });
    expect(persisted.sessions).toEqual(saved.sessions);
    expect(persisted.active_tab).toEqual({ ...saved.active_tab, kind: "session" });

    fireEvent.click(sidebarAction("Choose host to connect"));
    fireEvent.click(screen.getByRole("option", { name: "Build server" }));
    const preferredOption = screen.getByRole("option", { name: /VPN/ });
    expect(preferredOption.getAttribute("aria-selected")).toBe("true");
    const methodSearch = screen.getByRole("combobox", { name: "Filter connection methods" });
    expect(document.activeElement).toBe(methodSearch);
    expect(methodSearch.getAttribute("aria-activedescendant")).toBe(preferredOption.id);
    expect(api.probeSshHost).not.toHaveBeenCalled();
    if (preferred) fireEvent.keyDown(methodSearch, { key: "Enter", code: "Enter" });
    else fireEvent.click(screen.getByRole("option", { name: /^SSH/ }));
    const expected = {
      kind: "ssh", host_id: "test-id", host_name: "Build server", method_id: preferred ? "vpn" : "default",
      destination: preferred ? "vpn.example" : "test", remote_info: remoteInfo,
    };
    await waitFor(() => expect(api.inspectKnownSessions).toHaveBeenCalledExactlyOnceWith(expected, ["known-id"]));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(api.probeSshHost.mock.calls[0][0]).toEqual(expected);
    if (preferred) {
      await waitFor(() => expect(attachment.connect).toHaveBeenCalledOnce());
      expect(attachment.connect.mock.calls[0][0]).toMatchObject({ target: expected, session_id: "known-id" });
    } else {
      expect(attachment.connect).not.toHaveBeenCalled();
    }
    expect(api.updateHosts.mock.calls.slice(-1)[0][1].hosts[0].preferred_method_id).toBe("vpn");
    expect(api.killSession).not.toHaveBeenCalled();
  });

  function hostsWithMissingAlias() {
    const hosts = hostSnapshot();
    hosts.document.hosts[0].connection_methods[0].ssh_config_alias = "removed-alias";
    hosts.document.hosts[0].connection_methods.push({
      method_id: "backup", name: "Backup", target: { kind: "ssh", destination: "backup.example" },
    });
    return hosts;
  }

  function mockMissingAliasWithBackup() {
    let connected = false;
    api.sshConnectionStatus.mockImplementation(async () => ({ connected, manually_disconnected: false }));
    api.probeSshHost.mockImplementationOnce(async () => {
      connected = true;
      return remoteInfo;
    });
    const hosts = hostsWithMissingAlias();
    api.loadHosts.mockResolvedValue(hosts);
    return hosts.document;
  }

  async function selectedBackupMethod() {
    const backup = await screen.findByRole("option", { name: /^Backup/, selected: true });
    const preferred = screen.getByRole("option", { name: /^SSH/, selected: false });
    expect(preferred).toHaveProperty("disabled", true);
    expect(preferred.textContent).toContain("Unavailable");
    expect(backup).toHaveProperty("disabled", false);
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
    return backup;
  }

  it.each(["picker", "sidebar"])("offers a working alternative when the preferred SSH alias is missing via %s", async (entry) => {
    mockMissingAliasWithBackup();
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Host actions for test" });
    if (entry === "picker") {
      fireEvent.click(sidebarAction("Choose host to connect"));
      fireEvent.click(screen.getByRole("option", { name: "test" }));
    } else {
      const connect = within(await openHostActions("test")).getByRole("menuitem", { name: "Connect to test" });
      expect(connect).toHaveProperty("disabled", false);
      fireEvent.click(connect);
    }
    fireEvent.click(await selectedBackupMethod());
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(api.probeSshHost).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      host_id: "test-id", method_id: "backup", destination: "backup.example",
    }), expect.any(String), expect.any(Function));
    expect(api.updateHosts.mock.calls.slice(-1)[0][1].hosts[0].preferred_method_id).toBe("default");
  });

  it.each(["saved tab", "empty workspace"])("opens the chosen SSH session via a backup from the %s when the preferred alias is missing", async (entry) => {
    const hosts = mockMissingAliasWithBackup();
    const saved = snapshot();
    saved.document.sessions.unshift({
      host_id: "test-id", session_id: "first-id", name: "first shell", last_known_cwd: "/first", last_known_cwd_display: "~/first",
    });
    if (entry === "saved tab") {
      saved.document.tabs.unshift({ kind: "session", host_id: "test-id", session_id: "first-id" });
    } else {
      saved.document.tabs = [];
      saved.document.active_tab = null;
    }
    api.loadWorkspace.mockResolvedValue(saved);
    const { sessions, shell_states } = restoreWorkspace(saved.document, hosts);
    let finish!: () => void;
    api.inspectKnownSessions.mockImplementation((target: ConnectionTarget, ids: string[]) => new Promise((resolve) => {
      finish = () => resolve(sessions.filter((session) => ids.includes(session.session_id)).map((session) => ({
        session_id: session.session_id,
        session: { ...session, target, status: "running", next_sequence: "42" },
        shell_state: shell_states.get(sessionKey(session)) ?? null, error: null,
      })));
    }));
    render(<TerminalPage />);
    const action = entry === "saved tab"
      ? within(await screen.findByRole("region", { name: "remembered" })).getByRole("button", { name: "Choose connection" })
      : within(await screen.findByRole("list", { name: "Remembered sessions" })).getByRole("button", { name: /remembered.*test/i });
    expectNoSshActivation();
    fireEvent.click(action);
    fireEvent.click(await selectedBackupMethod());

    const route = expect.objectContaining({ host_id: "test-id", method_id: "backup", destination: "backup.example" });
    await waitFor(() => expect(api.inspectKnownSessions).toHaveBeenCalledExactlyOnceWith(route, expect.arrayContaining(["known-id"])));
    expect(api.probeSshHost).toHaveBeenCalledExactlyOnceWith(route, expect.any(String), expect.any(Function));
    expect(attachment.connect).not.toHaveBeenCalled();
    await act(async () => finish());
    await waitFor(() => expect(attachment.connect).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ target: route, session_id: "known-id", next_sequence: "42" }),
      expect.objectContaining({ exact_session_id: true }),
    ));
    expect(screen.getByRole("tab", { name: "remembered on test", selected: true })).toBeTruthy();
    expect(api.updateHosts.mock.lastCall?.[1].hosts[0].preferred_method_id).toBe("default");
  });

  it.each(["host missing", "all methods unavailable"])("allows copying the saved path and closing the tab without SSH when %s", async (reason) => {
    const user = userEvent.setup();
    const write = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue(undefined);
    const hosts = hostsWithMissingAlias();
    if (reason === "host missing") hosts.document.hosts.shift();
    else hosts.document.hosts[0].connection_methods[1].ssh_config_alias = "removed-backup";
    api.loadHosts.mockResolvedValue(hosts);
    render(<TerminalPage />);
    const saved = within(await screen.findByRole("region", { name: "remembered" }));
    expect(saved.getByText("This host is no longer available.")).toBeTruthy();
    const copy = saved.getByRole("button", { name: "Copy folder path" });
    expect(saved.getAllByRole("button")).toEqual([copy, saved.getByRole("button", { name: "Close tab" })]);
    await user.click(copy);
    expect(write).toHaveBeenCalledExactlyOnceWith("/work");
    fireEvent.click(saved.getByRole("button", { name: "Close tab" }));
    const empty = await screen.findByRole("region", { name: "Open a terminal" });
    expect(within(empty).queryByRole("list", { name: "Remembered sessions" })).toBeNull();
    expect(api.sessionCache).toHaveBeenCalledWith(expect.objectContaining({
      kind: "archive", session_id: "known-id", target: undefined,
    }));
    expectNoSshActivation();
  });

  it.each([false, true])("removes only unshared host credentials (gateway route: %s)", async (routed) => {
    const catalog = hostSnapshot();
    const document = catalog.document;
    document.hosts[1].connection_methods[0].target = { kind: "ssh", destination: "test", user: "another-account" };
    if (routed) {
      document.ssh_gateways = [
        { gateway_id: "edge-a", name: "Edge A", destination: "edge.example", user: "deploy", port: 2222 },
        { gateway_id: "edge-b", name: "Edge B", destination: "edge.example", user: "deploy", port: 2222 },
      ];
      document.hosts[0].connection_methods[0].target.gateway_route = [{ gateway_id: "edge-a", mode: "native_only" }];
      document.hosts[1].connection_methods[0].target.gateway_route = [{ gateway_id: "edge-b", mode: "native_only" }];
    }
    document.hosts[0].connection_methods.push({
      method_id: "private", name: "Private method", target: { kind: "ssh", destination: "private.example" },
    });
    api.loadHosts.mockResolvedValue(catalog);
    render(<TerminalPage />);
    await chooseHostAction("test", "Host settings for test");
    fireEvent.click(screen.getByRole("button", { name: "Remove host…" }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm remove host" }));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Host actions for test" })).toBeNull());
    expect(api.disconnectSshHost).toHaveBeenCalledExactlyOnceWith(
      expect.arrayContaining([
        expect.objectContaining({ host_id: "test-id", destination: "test" }),
        expect.objectContaining({ host_id: "test-id", destination: "private.example" }),
      ]),
      expect.arrayContaining([expect.objectContaining({ host_id: "unused-id", destination: "test", user: "another-account" })]),
    );
    expect(api.forgetSshCredentials).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      host_id: "test-id", destination: "private.example", method_id: "private",
    }));
    expect(screen.getByRole("button", { name: "Host actions for unused" })).toBeTruthy();
    expect(api.killSession).not.toHaveBeenCalled();
  });

  it("rejects removal of a linked hop before touching credentials, forwards, or sessions", async () => {
    const catalog = hostSnapshot();
    catalog.document.hosts[1].connection_methods[0].target.gateway_route = [
      { host_id: "test-id", method_id: "default", mode: "automatic" },
    ];
    const saved = snapshot();
    saved.document.port_forwards = [{
      forward_id: "linked-forward", host_id: "test-id", name: "Web", enabled: true,
      bind_address: "127.0.0.1", local_port: 8080, remote_host: "localhost", remote_port: 80,
    }];
    api.loadHosts.mockResolvedValue(catalog);
    api.loadWorkspace.mockResolvedValue(saved);
    const known = restoreWorkspace(saved.document, catalog.document).sessions[0];
    Object.assign(attachment.state, { phase: "attached", session: known } satisfies Partial<AttachmentViewState>);
    render(<TerminalPage />);
    await chooseHostAction("test", "Host settings for test");
    fireEvent.click(screen.getByRole("button", { name: "Remove host…" }));
    const remove = screen.getByRole("button", { name: "Confirm remove host" });
    api.configurePortForward.mockClear();
    const saved_before = api.updateWorkspace.mock.calls.length;
    fireEvent.click(remove);
    await screen.findByText("This host is used as a hop by unused. Edit those routes before removing it.");
    expect(api.disconnectSshHost).not.toHaveBeenCalled();
    expect(api.forgetSshCredentials).not.toHaveBeenCalled();
    expect(api.configurePortForward).not.toHaveBeenCalled();
    expect(attachment.detach).not.toHaveBeenCalled();
    expect(api.updateHosts).not.toHaveBeenCalled();
    expect(api.updateWorkspace).toHaveBeenCalledTimes(saved_before);
    expect(screen.getByRole("button", { name: "Host actions for test" })).toBeTruthy();
    expect(screen.getByRole("tab", { name: "remembered on test" })).toBeTruthy();
  });

  it("deletes an unshared credential scope once when removing its only host", async () => {
    render(<TerminalPage />);
    await chooseHostAction("test", "Host settings for test");
    fireEvent.click(screen.getByRole("button", { name: "Remove host…" }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm remove host" }));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Host actions for test" })).toBeNull());
    expect(api.forgetSshCredentials).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      host_id: "test-id", destination: "test",
    }));
  });

  function savedHostWithTwoMethods(active_method: string) {
    const hosts = hostSnapshot();
    hosts.document.hosts[0].remote_info = remoteInfo;
    hosts.document.hosts[0].connection_methods.push({
      method_id: "backup", name: "Backup", target: { kind: "ssh", destination: "backup.example" },
    });
    api.loadHosts.mockResolvedValue(hosts);
    api.sshConnectionStatus.mockImplementation(async (target: ConnectionTarget) => ({
      connected: target.kind === "ssh" && target.host_id === "test-id" && target.method_id === active_method,
      manually_disconnected: false,
    }));
  }

  it.each(["Host settings for test", "Port forwarding for test", "Connect to test"])(
    "returns focus to the host menu trigger after Escape from %s",
    async (action) => {
      savedHostWithTwoMethods("offline");
      render(<TerminalPage />);
      const trigger = await screen.findByRole("button", { name: "Host actions for test" });
      await chooseHostAction("test", action);
      const dialog = await screen.findByRole("dialog");
      if (action === "Connect to test") {
        expect(within(dialog).getByRole("combobox", { name: "Filter connection methods" })).toBeTruthy();
      }
      fireEvent.keyDown(document.activeElement ?? dialog, { key: "Escape" });
      await waitFor(() => expect(document.activeElement).toBe(trigger));
      expect(screen.queryByRole("dialog")).toBeNull();
      expect(api.probeSshHost).not.toHaveBeenCalled();
      expect(attachment.connect).not.toHaveBeenCalled();
      expect(attachment.detach).not.toHaveBeenCalled();
    },
  );

  it("opens the exact saved session through its verified SSH method without another probe", async () => {
    savedHostWithTwoMethods("default");
    render(<TerminalPage />);
    const card = within(await screen.findByRole("region", { name: "remembered" }));
    const connect = await card.findByRole("button", { name: "Connect session" });
    expect(card.getByText("SSH connected")).toBeTruthy();
    expectNoSshActivation();
    fireEvent.click(connect);
    await waitFor(() => expect(attachment.connect).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({
        session_id: "known-id",
        target: expect.objectContaining({ host_id: "test-id", method_id: "default", remote_info: remoteInfo }),
      }),
      expect.objectContaining({ exact_session_id: true }),
    ));
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it.each(["default", "backup"])("keeps the method picker available when %s is connected", async (method) => {
    savedHostWithTwoMethods(method);
    render(<TerminalPage />);
    await screen.findByRole("status", { name: "Host connection for test: SSH connected" });
    const card = within(screen.getByRole("region", { name: "remembered" }));
    expect(!!card.queryByRole("button", { name: "Connect session" })).toBe(method === "default");
    fireEvent.click(card.getByRole("button", { name: "Choose connection" }));
    await screen.findByRole("option", { name: /^Backup/ });
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  it("rechecks the saved SSH method if the window wakes with a stale Connect session button", async () => {
    savedHostWithTwoMethods("default");
    render(<TerminalPage />);
    const card = within(await screen.findByRole("region", { name: "remembered" }));
    const connect = await card.findByRole("button", { name: "Connect session" });
    const time = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 60_000);
    try {
      fireEvent.click(connect);
    } finally {
      time.mockRestore();
    }
    await screen.findByRole("option", { name: /^Backup/ });
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  it("shows the saved session and folder before explicitly connecting its host", async () => {
    const known = restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0];
    api.inspectKnownSessions.mockResolvedValueOnce([
      {
        session_id: known.session_id,
        session: { ...known, status: "running", next_sequence: "42" },
        shell_state: null,
        error: null,
      },
    ]);
    let authenticated!: () => void;
    api.probeSshHost.mockImplementationOnce(
      () =>
        new Promise<typeof remoteInfo>((resolve) => {
          authenticated = () => resolve(remoteInfo);
        }),
    );
    render(<TerminalPage />);
    const saved = within(await screen.findByRole("region", { name: "remembered" }));
    const connect = saved.getByRole("button", { name: "Connect host" });
    expect(saved.getByRole("heading", { name: "remembered" })).toBeTruthy();
    expect(saved.getByText("test")).toBeTruthy();
    expect(saved.getByText("Last known folder")).toBeTruthy();
    expect(saved.getByText("~/work")).toBeTruthy();
    const footer = screen.getByLabelText("Workspace status");
    expect(footer.textContent).toContain("Saved");
    expect(footer.textContent).not.toContain("No session");
    const row = screen.getByRole("button", { name: /~\/work.*remembered/ });
    expect(within(row).getByText("Saved")).toBeTruthy();
    expect(row.getAttribute("aria-description")).toContain("This session has not been checked");
    expect(api.listSessions).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    fireEvent.click(connect);
    expect(screen.getByRole("dialog", { name: "Connecting to host" })).toBeTruthy();
    expect(screen.queryByRole("option", { name: "Connect" })).toBeNull();
    await waitFor(() => expect(api.probeSshHost).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ host_id: "test-id", destination: "test" }), expect.any(String), expect.any(Function),
    ));
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
    await act(async () => authenticated());
    await waitFor(() => expect(attachment.connect).toHaveBeenCalledTimes(1));
    expect(attachment.connect.mock.calls[0][1]).toMatchObject({ exact_session_id: true });
    expect(attachment.connect.mock.calls[0][0]).toMatchObject({
      session_id: "known-id",
      target: { host_id: "test-id", destination: "test" },
      status: "running",
      next_sequence: "42",
    });
    expect(api.inspectKnownSessions).toHaveBeenCalledExactlyOnceWith(
      { kind: "ssh", destination: "test", host_id: "test-id", host_name: "test", method_id: "default", remote_info: remoteInfo },
      ["known-id"],
    );
    expect(api.listSessions).not.toHaveBeenCalled();
  });

  it("copies the saved folder by keyboard without connecting or replacing the selectable label", async () => {
    const user = userEvent.setup();
    const write = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue(undefined);
    const snapshotWithPath = snapshot();
    const session = snapshotWithPath.document.sessions[0];
    session.last_known_cwd = "/work/Release notes";
    session.last_known_cwd_display = "~/Release notes";
    api.loadWorkspace.mockResolvedValue(snapshotWithPath);
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: false });
    render(<TerminalPage />);
    const saved = within(await screen.findByRole("region", { name: "remembered" }));
    const active = screen.getByRole("tab", { name: "remembered on test", selected: true });
    const label = saved.getByText("~/Release notes");
    expect(label.closest("button")).toBeNull();
    const copy = saved.getByRole("button", { name: "Copy folder path" });
    copy.focus();
    await user.keyboard("{Enter}");
    expect(write).toHaveBeenCalledExactlyOnceWith("/work/Release notes");
    expect(await saved.findByText("Copied")).toBeTruthy();
    expect(document.activeElement).toBe(copy);
    expect(saved.getByText("~/Release notes")).toBe(label);
    expect(screen.getByRole("tab", { selected: true })).toBe(active);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
    expect(api.createSession).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it("returns from the sidebar to the selected saved tab without connecting on Escape", async () => {
    const user = userEvent.setup();
    render(<TerminalPage />);
    const tab = await screen.findByRole("tab", { selected: true });
    nativeCommand(COMMAND_IDS.showActiveSession);
    expect(document.activeElement).toBe(screen.getByRole("button", { name: / — remembered$/ }));
    const trigger = screen.getByRole("button", { name: "Session actions for remembered" });
    await user.click(trigger);
    await user.keyboard("{Escape}");
    expect(document.activeElement).toBe(trigger);
    await user.keyboard("{Escape}");
    expect(document.activeElement).toBe(tab);
    expect(screen.getByRole("tab", { selected: true })).toBe(tab);
    expectNoSshActivation();
  });

  it.each(["sidebar", "New shell", "Copy folder path", "Connect host", "footer"])(
    "reveals the whole saved tab after Escape from %s without connecting",
    async (origin) => {
      render(<TerminalPage />);
      const saved = within(await screen.findByRole("region", { name: "remembered" }));
      const tab = screen.getByRole("tab", { selected: true });
      const strip = tab.closest<HTMLElement>('[role="tablist"]')!;
      Object.defineProperties(strip, { clientWidth: { value: 240 }, scrollWidth: { value: 600 } });
      vi.spyOn(strip, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 240, 40));
      vi.spyOn(tab.closest(".terminal-tab")!, "getBoundingClientRect").mockImplementation(() =>
        new DOMRect(-strip.scrollLeft, 0, 150, 40));
      const button = origin === "sidebar" ? screen.getByRole("button", { name: / — remembered$/ })
        : origin === "New shell" ? sidebarAction("New shell")
        : origin === "footer" ? screen.getByRole("button", { name: "Terminal statistics" })
        : saved.getByRole("button", { name: origin });
      button.focus();
      strip.scrollLeft = 310;
      for (const ignored of [{ repeat: true }, { ctrlKey: true }, { isComposing: true }]) {
        fireEvent.keyDown(button, { key: "Escape", ...ignored });
        expect(document.activeElement).toBe(button);
        expect(strip.scrollLeft).toBe(310);
      }
      fireEvent.keyDown(button, { key: "Escape" });
      expect(document.activeElement).toBe(tab);
      expect(strip.scrollLeft).toBe(0);
      expectNoSshActivation();
    },
  );

  it("keeps a saved path selectable after a denied copy and allows retry", async () => {
    const user = userEvent.setup();
    const write = vi.spyOn(navigator.clipboard, "writeText").mockRejectedValueOnce(new Error("Denied"))
      .mockResolvedValue(undefined);
    render(<TerminalPage />);
    const details = within(await screen.findByRole("region", { name: "remembered" }));
    const copy = details.getByRole("button", { name: "Copy folder path" });
    await user.click(copy);
    expect(await details.findByText("Could not copy")).toBeTruthy();
    expect(details.getByText("~/work").closest("button")).toBeNull();
    await user.click(copy);
    expect(await details.findByText("Copied")).toBeTruthy();
    expect(details.queryByText("Could not copy")).toBeNull();
    expect(write.mock.calls).toEqual([["/work"], ["/work"]]);
    expectNoSshActivation();
  });

  it("keeps pending copy feedback with its saved tab even if the next folder is identical", async () => {
    const user = userEvent.setup();
    let finish!: () => void;
    const write = vi.spyOn(navigator.clipboard, "writeText")
      .mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }));
    const saved = snapshot();
    saved.document.sessions.push({
      ...saved.document.sessions[0], host_id: "unused-id", session_id: "second", name: "another shell",
    });
    saved.document.tabs.push({ kind: "session", host_id: "unused-id", session_id: "second" });
    api.loadWorkspace.mockResolvedValue(saved);
    render(<TerminalPage />);
    const previous = within(await screen.findByRole("region", { name: "remembered" }));
    await user.click(previous.getByRole("button", { name: "Copy folder path" }));
    fireEvent.click(screen.getByRole("button", { name: "Close remembered tab" }));
    const next = within(await screen.findByRole("region", { name: "another shell" }));
    await act(async () => finish());
    expect(next.queryByText("Copied")).toBeNull();
    expect(next.getByText("~/work")).toBeTruthy();
    expect(write).toHaveBeenCalledExactlyOnceWith("/work");
    expectNoSshActivation();
  });

  it("does not offer to copy a saved folder with only an abbreviated label", async () => {
    const saved = snapshot();
    saved.document.sessions[0].last_known_cwd = null;
    api.loadWorkspace.mockResolvedValue(saved);
    render(<TerminalPage />);
    const details = within(await screen.findByRole("region", { name: "remembered" }));
    expect(details.queryByRole("button", { name: "Copy folder path" })).toBeNull();
  });

  it("omits the folder when switching to a saved tab without a recorded path", async () => {
    const saved = snapshot();
    saved.document.sessions.push({
      host_id: "unused-id", session_id: "second", name: "another shell", last_known_cwd: null, last_known_cwd_display: null,
    });
    saved.document.tabs.push({ kind: "session", host_id: "unused-id", session_id: "second" });
    api.loadWorkspace.mockResolvedValue(saved);
    render(<TerminalPage />);
    const previous = await screen.findByRole("region", { name: "remembered" });
    expect(within(previous).getByText("~/work")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Close remembered tab" }));
    await screen.findByRole("tab", { name: "another shell on unused", selected: true });
    const next = within(screen.getByRole("region", { name: "another shell" }));
    expect(next.getByText("unused")).toBeTruthy();
    expect(next.queryByText("Last known folder")).toBeNull();
    expect(next.queryByText("~/work")).toBeNull();
    expect(next.queryByRole("button", { name: "Copy folder path" })).toBeNull();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  it("shows attachment recovery controls in place of saved session details", async () => {
    const session = restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0];
    const { rerender } = render(<TerminalPage />);
    await screen.findByRole("region", { name: "remembered" });
    Object.assign(attachment.state, { session, phase: "disconnected", error_code: "ssh_connection_failed", message: "Connection lost" });
    rerender(<TerminalPage />);
    const banner = await screen.findByRole("status", { name: "Session connection" });
    expect(within(banner).getByRole("button", { name: "Reconnect" })).toBeTruthy();
    expect(screen.queryByRole("region", { name: "remembered" })).toBeNull();
    expect(screen.getByLabelText("Workspace status").textContent).not.toContain("Saved");

    Object.assign(attachment.state, { phase: "ended", error_code: null, message: "Session exited" });
    rerender(<TerminalPage />);
    await findPaneExitClose("Session exited");
    expect(screen.queryByRole("region", { name: "remembered" })).toBeNull();
    expect(screen.queryByRole("status", { name: "Session connection" })).toBeNull();
  });

  it("shows connected masters and checks disconnected hosts without authenticating or persisting status", async () => {
    const saved = snapshot();
    saved.document.sessions.push({
      ...saved.document.sessions[0], host_id: "unused-id", session_id: "other-id",
    });
    saved.document.tabs.push({ host_id: "unused-id", session_id: "other-id" });
    api.loadWorkspace.mockResolvedValue(saved);
    const catalog = hostSnapshot();
    catalog.document.hosts[0].connection_methods.push({
      method_id: "vpn", name: "VPN", target: { kind: "ssh", destination: "vpn.example" },
    });
    catalog.document.hosts[1].remote_info = remoteInfo;
    api.loadHosts.mockResolvedValue(catalog);
    api.sshConnectionStatus.mockImplementation(async (target: ConnectionTarget) => ({
      connected: target.kind === "ssh" && target.destination === "vpn.example",
      manually_disconnected: false,
    }));
    render(<TerminalPage />);

    const connected = await screen.findByRole("status", { name: "Host connection for test: SSH connected" });
    expect(connected.getAttribute("aria-description")).toContain("Connected methods: VPN");
    expect(connected.getAttribute("aria-description")).toContain("does not freshly verify remote responsiveness or terminal health");
    expect(connected.getAttribute("data-connected")).toBe("true");
    const connected_menu = await openHostActions("test");
    expect(within(connected_menu).getByRole("menuitem", { name: "Disconnect host test" })).toBeTruthy();
    fireEvent.keyDown(connected_menu, { key: "Escape" });
    const connectedTab = screen.getByRole("tab", { name: "remembered on test" });
    const otherTab = screen.getByRole("tab", { name: "remembered on unused" });
    expect(within(connectedTab).getByText("test")).toBeTruthy();
    expect(within(otherTab).getByText("unused")).toBeTruthy();
    expect(within(connectedTab).getByText("Saved")).toBeTruthy();
    expect(connectedTab.getAttribute("data-attachment-status")).toBe("saved");
    expect(otherTab.getAttribute("data-attachment-status")).toBe("saved");
    expect(await screen.findByRole("status", { name: "Host connection for unused: SSH unavailable" })).toBeTruthy();
    const unused_menu = await openHostActions("unused");
    expect(within(unused_menu).getByRole("menuitem", { name: "Connect to unused" })).toBeTruthy();
    fireEvent.keyDown(unused_menu, { key: "Escape" });
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.sshReachability).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ host_id: "unused-id" }));
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
    expect(api.updateHosts).not.toHaveBeenCalled();
    expect(api.updateWorkspace).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();

    // Manual refresh must bypass the greeting cache even when discovery and
    // configured routes are unchanged.
    api.sshReachability.mockResolvedValue({ state: "available", reason: null, message: null });
    fireEvent.click(sidebarAction("Refresh sessions"));
    expect(await screen.findByRole("status", { name: "Host connection for unused: SSH available" })).toBeTruthy();
    expect(api.sshReachability).toHaveBeenCalledTimes(2);
    expect(api.probeSshHost).not.toHaveBeenCalled();
    const refreshed_menu = await openHostActions("unused");
    expect(within(refreshed_menu).getByRole("menuitem", { name: "Connect to unused" })).toBeTruthy();
    expect(within(refreshed_menu).queryByRole("menuitem", { name: "Disconnect host unused" })).toBeNull();
  });

  it("disconnects a host while preserving its tab, sessions, and enabled forwards, then resumes explicitly", async () => {
    api.sshReachability.mockResolvedValue({ state: "available", reason: null, message: null });
    const saved = snapshot();
    const forward: WorkspacePortForward = {
      host_id: "test-id", forward_id: "web", name: "Web", enabled: true,
      bind_address: "127.0.0.1", local_port: 8080, remote_host: "localhost", remote_port: 80,
    };
    saved.document.port_forwards = [forward];
    api.loadWorkspace.mockResolvedValue(saved);
    const known = restoreWorkspace(saved.document, hostSnapshot().document).sessions[0];
    Object.assign(attachment.state, { phase: "attached", session: known } satisfies Partial<AttachmentViewState>);
    attachment.detach.mockImplementationOnce(async () => {
      attachment.state.phase = "idle";
  attachment.state.error_code = null;
  attachment.state.message = null;
      attachment.state.session = null;
    });
    let manuallyDisconnected = false;
    let finishDisconnect!: () => void;
    api.sshConnectionStatus.mockImplementation(async (target: ConnectionTarget) => ({
      connected: target.kind === "ssh" && (target.host_id !== "test-id" || !manuallyDisconnected),
      manually_disconnected: target.kind === "ssh" && target.host_id === "test-id" && manuallyDisconnected,
    }));
    api.disconnectSshHost.mockImplementationOnce(() => new Promise<void>((resolve) => {
      finishDisconnect = () => { manuallyDisconnected = true; resolve(); };
    }));
    api.probeSshHost.mockImplementation(async () => {
      manuallyDisconnected = false;
      return remoteInfo;
    });
    api.inspectKnownSessions.mockImplementation(async (target: ConnectionTarget) => [{
      session_id: known.session_id,
      session: { ...known, target, status: "running" }, shell_state: null, error: null,
    }]);
    render(<TerminalPage />);
    await screen.findByRole("status", { name: "Host connection for test: SSH connected" });
    await waitFor(() => expect(api.listPortForwards).toHaveBeenCalledOnce());
    const savedBefore = api.updateWorkspace.mock.calls.length;
    api.configurePortForward.mockClear();
    api.listPortForwards.mockClear();

    await chooseHostAction("test", "Disconnect host test");
    await waitFor(() => expect(api.disconnectSshHost).toHaveBeenCalledOnce());
    expect(screen.getByRole("status", { name: "Host connection for test: Disconnecting…" })).toBeTruthy();
    const pending_menu = await openHostActions("test");
    expect(within(pending_menu).getByRole("menuitem", { name: "Disconnect host test" })).toHaveProperty("disabled", true);
    fireEvent.keyDown(pending_menu, { key: "Escape" });
    expect(attachment.detach).toHaveBeenCalledOnce();
    expect(attachment.cancelPendingConnection).toHaveBeenCalledWith(known);
    expect(api.disconnectSshHost).toHaveBeenCalledWith([known.target]);
    await act(async () => finishDisconnect());

    const disconnected = await screen.findByRole("status", { name: "Host connection for test: Disconnected manually" });
    expect(disconnected.getAttribute("aria-description")).toContain("manual disconnect");
    expect(disconnected.getAttribute("data-connected")).toBe("false");
    expect(screen.getByRole("button", { name: "~/work — remembered" })).toBeTruthy();
    expect(screen.getByRole("tab", { name: "remembered on test" })).toHaveProperty("ariaSelected", "true");
    expect(api.updateWorkspace).toHaveBeenCalledTimes(savedBefore);
    expect(api.updateHosts).not.toHaveBeenCalled();
    expect(api.killSession).not.toHaveBeenCalled();
    expect(api.forgetSshCredentials).not.toHaveBeenCalled();

    fireEvent.click(sidebarAction("Refresh sessions"));
    fireEvent.click(screen.getByRole("button", { name: "~/work — remembered" }));
    fireEvent.click(screen.getByRole("button", { name: "Ports" }));
    await screen.findByRole("button", { name: /Web.*Waiting for SSH/ });
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(attachment.reconnect).not.toHaveBeenCalled();
    expect(api.configurePortForward).not.toHaveBeenCalled();
    expect(api.listPortForwards).not.toHaveBeenCalledWith(
      expect.objectContaining({ host_id: "test-id" }),
    );

    fireEvent.click(screen.getByRole("button", { name: "Sessions" }));
    await chooseHostAction("test", "Connect to test");
    await waitFor(() => expect(attachment.connect).toHaveBeenCalledOnce());
    await waitFor(() => expect(screen.getByRole("status", { name: /^Host connection for test:/ })
      .getAttribute("data-connected")).toBe("true"));
    expect(api.probeSshHost).toHaveBeenCalledOnce();
    expect(api.configurePortForward).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ host_id: "test-id" }), forward, true,
    );
    const persisted = api.updateWorkspace.mock.calls.slice(-1)[0]![1] as WorkspaceDocument;
    expect(persisted.sessions).toEqual(saved.document.sessions);
    expect(persisted.tabs).toEqual([{ kind: "session", host_id: "test-id", session_id: "known-id" }]);
    expect(persisted.port_forwards).toEqual([forward]);
    expect(api.killSession).not.toHaveBeenCalled();
    expect(api.forgetSshCredentials).not.toHaveBeenCalled();
  });

  it("disconnects a non-active host without detaching the active host", async () => {
    api.sshReachability.mockResolvedValue({ state: "available", reason: null, message: null });
    const saved = snapshot();
    saved.document.sessions.push({
      host_id: "unused-id", session_id: "other-id", name: "other shell",
      last_known_cwd: null, last_known_cwd_display: null,
    });
    saved.document.tabs.push({ host_id: "unused-id", session_id: "other-id" });
    api.loadWorkspace.mockResolvedValue(saved);
    const restored = restoreWorkspace(saved.document, hostSnapshot().document);
    Object.assign(attachment.state, { phase: "attached", session: restored.sessions[0] } satisfies Partial<AttachmentViewState>);
    render(<TerminalPage />);
    await chooseHostAction("unused", "Disconnect host unused");
    const disconnected = await screen.findByRole("status", { name: "Host connection for unused: Disconnected manually" });
    expect(disconnected.getAttribute("aria-description")).toContain("manual disconnect");
    expect(disconnected.getAttribute("data-connected")).toBe("false");

    expect(api.disconnectSshHost).toHaveBeenCalledExactlyOnceWith([restored.sessions[1].target]);
    expect(attachment.detach).not.toHaveBeenCalled();
    expect(attachment.cancelPendingConnection).toHaveBeenCalledExactlyOnceWith(restored.sessions[1]);
    expect(screen.getByRole("tab", { name: "remembered on test" })).toHaveProperty("ariaSelected", "true");
    expect(screen.getByRole("tab", { name: "other shell on unused" })).toBeTruthy();
    expect(api.updateHosts).not.toHaveBeenCalled();
    expect(api.updateWorkspace).not.toHaveBeenCalled();
    expect(api.killSession).not.toHaveBeenCalled();
  });

  it.each([
    ["authentication", false],
    ["authentication", true],
    ["forward refresh", false],
    ["forward refresh", true],
  ] as const)("does not resume when another client disconnects during %s (master still connected: %s)", async (stage, master_still_connected) => {
    let finish!: () => void;
    let manuallyDisconnected = false;
    api.sshConnectionStatus.mockImplementation(async () => ({
      connected: master_still_connected || !manuallyDisconnected,
      manually_disconnected: manuallyDisconnected,
    }));
    if (stage === "authentication") {
      api.probeSshHost.mockImplementationOnce(() => new Promise<typeof remoteInfo>((resolve) => {
        finish = () => resolve(remoteInfo);
      }));
    } else {
      api.listPortForwards.mockImplementationOnce(() => new Promise<[]>((resolve) => {
        finish = () => resolve([]);
      }));
    }
    render(<TerminalPage />);
    fireEvent.click(await screen.findByRole("button", { name: "Connect host" }));
    await waitFor(() => expect(stage === "authentication" ? api.probeSshHost : api.listPortForwards).toHaveBeenCalledOnce());
    manuallyDisconnected = true;
    await act(async () => finish());

    await screen.findByRole("dialog", { name: "Could not connect" });
    expect(screen.getByText("This host was disconnected. Connect again to resume.")).toBeTruthy();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(api.listSessions).not.toHaveBeenCalled();
    expect(api.createSession).not.toHaveBeenCalled();
    expect(api.killSession).not.toHaveBeenCalled();
    if (stage === "authentication") {
      expect(api.updateHosts).not.toHaveBeenCalled();
      expect(api.updateWorkspace).not.toHaveBeenCalled();
    }
  });

  it("restores only attached sessions and requests free controls without prompting or selecting a background tab", async () => {
    const hosts = hostSnapshot();
    hosts.document.hosts[0].remote_info = remoteInfo;
    api.loadHosts.mockResolvedValue(hosts);
    const saved = snapshot();
    saved.document.schema_version = 10;
    saved.document.host_identities = [{ host_id: "test-id", remote_info: remoteInfo }];
    for (const session_id of ["fixed", "offline"]) {
      const tab = { host_id: "local", session_id };
      saved.document.tabs.push(tab);
      saved.document.sessions.push({ ...tab, name: session_id, last_known_cwd: null, last_known_cwd_display: null });
    }
    saved.document.attached_tabs = [
      { host_id: "test-id", session_id: "known-id", resize_with_window: true },
      { host_id: "local", session_id: "fixed", resize_with_window: false },
    ];
    api.loadWorkspace.mockResolvedValue(saved);
    render(<StrictMode><TerminalPage /></StrictMode>);
    await waitFor(() => expect(attachment.connect).toHaveBeenCalledOnce());
    expect(attachment.connect).toHaveBeenCalledWith(
      expect.objectContaining({ session_id: "known-id", target: expect.objectContaining({ host_id: "test-id" }) }),
      { resize_with_window: true, resize_control: true, exact_session_id: true },
    );
    expect(attachment.restoreBackground).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ session_id: "fixed", target: { kind: "local" } }),
      { resize_with_window: false, resize_control: true, exact_session_id: true },
    );
    expect(screen.getByRole("tab", { name: "remembered on test" }).getAttribute("aria-selected")).toBe("true");
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.listSessions).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
    expect(api.createSession).not.toHaveBeenCalled();
  });

  it.each([false, true])("leaves the attached SSH tab saved if no master is available (paused %s)", async (paused) => {
    const hosts = hostSnapshot();
    hosts.document.hosts[0].remote_info = remoteInfo;
    api.loadHosts.mockResolvedValue(hosts);
    const saved = snapshot();
    saved.document.schema_version = 10;
    saved.document.host_identities = [{ host_id: "test-id", remote_info: remoteInfo }];
    saved.document.attached_tabs = [{ host_id: "test-id", session_id: "known-id", resize_with_window: false }];
    api.loadWorkspace.mockResolvedValue(saved);
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: paused });
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    await waitFor(() => expect(api.sshConnectionStatus).toHaveBeenCalled());
    if (paused) {
      await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({ schema_version: 10 }));
      expect(api.updateWorkspace.mock.lastCall?.[1].attached_tabs).toBeUndefined();
    } else {
      expect(api.updateWorkspace).not.toHaveBeenCalled();
    }
    expectNoSshActivation();
    expect(attachment.restoreBackground).not.toHaveBeenCalled();
  });

  it("automatically attaches only the selected local tab once for a legacy workspace", async () => {
    const saved = snapshot();
    saved.document.sessions.push({
      host_id: "local",
      session_id: "local-id",
      name: "local-shell",
      last_known_cwd: "/local",
      last_known_cwd_display: "~/local",
    });
    saved.document.active_tab = { host_id: "local", session_id: "local-id" };
    saved.document.tabs.push(saved.document.active_tab);
    api.loadWorkspace.mockResolvedValue(saved);
    const page = render(
      <StrictMode>
        <TerminalPage />
      </StrictMode>,
    );
    await waitFor(() => expect(attachment.connect).toHaveBeenCalledOnce());
    expect(attachment.connect.mock.calls[0]).toEqual([
      expect.objectContaining({
        session_id: "local-id",
        target: { kind: "local" },
      }),
      { resize_with_window: false, resize_control: true, exact_session_id: true },
    ]);
    page.rerender(
      <StrictMode>
        <TerminalPage />
      </StrictMode>,
    );
    expect(attachment.connect).toHaveBeenCalledOnce();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.listSessions).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
  });

  it("does not attach after failed or cancelled host authentication", async () => {
    api.probeSshHost.mockRejectedValueOnce(new Error("Authentication failed"));
    render(<TerminalPage />);
    fireEvent.click(
      await screen.findByRole("button", { name: "Connect host" }),
    );
    await screen.findByText("Authentication failed");
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();

    let authenticated!: () => void;
    api.probeSshHost.mockImplementationOnce(
      () =>
        new Promise<typeof remoteInfo>((resolve) => {
          authenticated = () => resolve(remoteInfo);
        }),
    );
    fireEvent.click(screen.getByRole("option", { name: "Retry" }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel quick input" }));
    await act(async () => authenticated());
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
    expect(api.cancelSshProbe).toHaveBeenCalledOnce();
  });

  it("archives a dismissed missing session locally before removing its tab and remembered entry", async () => {
    const restored = restoreWorkspace(snapshot().document, hostSnapshot().document, []);
    Object.assign(attachment.state, { phase: "disconnected", session: restored.sessions[0], error_code: "session_not_found", message: "Session no longer exists" });
    render(<TerminalPage />);
    const dismiss = await findPaneExitClose("Session no longer exists");
    expect(screen.queryByRole("region", { name: "Open a terminal" })).toBeNull();
    fireEvent.click(dismiss);
    await waitFor(() => expect(api.sessionCache).toHaveBeenCalledWith(expect.objectContaining({ kind: "archive", session_id: "known-id", reason: "Session no longer exists" })));
    await waitFor(() => expect(api.updateWorkspace).toHaveBeenLastCalledWith(expect.anything(), expect.objectContaining({ sessions: [], tabs: [] })));
    expect(api.killSession).not.toHaveBeenCalled();
  });

  it("keeps a missing tab available if its local archive cannot be saved", async () => {
    const restored = restoreWorkspace(snapshot().document, hostSnapshot().document, []);
    Object.assign(attachment.state, { phase: "disconnected", session: restored.sessions[0], error_code: "session_not_found", message: "Session no longer exists" });
    api.sessionCache.mockRejectedValueOnce(new Error("Local disk is full"));
    render(<TerminalPage />);
    fireEvent.click(await findPaneExitClose("Session no longer exists"));
    await screen.findByText("Local disk is full");
    expect(screen.getByRole("button", { name: "~/work — remembered" })).toBeTruthy();
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it("persists observed size and time, retaining both through disconnect and failed inspection", async () => {
    const { rerender } = render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    const last_seen_at_ms = Date.now() - 120_000;
    const terminal_size = { columns: 132, rows: 43, pixel_width: 1056, pixel_height: 688 };
    const observed: SessionSummary = {
      ...restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0],
      status: "running",
      terminal_size,
      terminal_size_known: true,
      last_seen_at_ms,
    };
    Object.assign(attachment.state, { phase: "attached", session: observed });
    rerender(<TerminalPage />);
    const latest = () => api.updateWorkspace.mock.calls.slice(-1)[0]?.[1].sessions[0];
    await waitFor(() => expect(latest()).toMatchObject({
      last_known_terminal_size: terminal_size, last_seen_at_ms,
    }));

    Object.assign(attachment.state, { phase: "disconnected", session: observed });
    rerender(<TerminalPage />);
    api.inspectKnownSessions.mockRejectedValueOnce(new Error("Remote connection unavailable"));
    fireEvent.click(sidebarAction("Refresh sessions"));
    const sidebar = screen.getByRole("complementary", { name: "ctmux sessions" });
    await within(sidebar).findByText(/^Remote connection unavailable/);
    expect(within(screen.getByRole("log", { name: "Notifications" })).queryByRole("article")).toBeNull();
    expect(latest()).toMatchObject({ last_known_terminal_size: terminal_size, last_seen_at_ms });

    const earlier = { ...observed, terminal_size: { ...terminal_size, columns: 80 }, last_seen_at_ms: last_seen_at_ms - 60_000 };
    api.inspectKnownSessions.mockResolvedValueOnce([{ session_id: observed.session_id, session: earlier, shell_state: null, error: null }]);
    fireEvent.click(sidebarAction("Refresh sessions"));
    await waitFor(() => expect(api.inspectKnownSessions).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(within(sidebar).queryByText(/^Remote connection unavailable/)).toBeNull());
    await waitFor(() => expect(api.updateWorkspace.mock.calls.slice(-1)[0]?.[1].sessions[0]).toMatchObject({
      last_known_terminal_size: terminal_size, last_seen_at_ms,
    }));
  });

  it.each(["active", "background"])("applies a manual inspection during %s heartbeat updates without regressing observations", async (position) => {
    const { rerender } = render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    const last_seen_at_ms = Date.now() - 60_000;
    const observed: SessionSummary = {
      ...restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0],
      status: "running", terminal_size_known: true, last_seen_at_ms,
    };
    const publish = (session: SessionSummary) => {
      if (position === "active") Object.assign(attachment.state, { phase: "attached", session });
      else attachment.states = [{ ...attachment.state, phase: "attached", session } as AttachmentViewState];
    };
    publish(observed);
    rerender(<TerminalPage />);
    await waitFor(() => expect(api.updateWorkspace.mock.calls.slice(-1)[0]?.[1].sessions[0].last_seen_at_ms).toBe(last_seen_at_ms));
    let finish!: (response: unknown) => void;
    api.inspectKnownSessions.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    fireEvent.click(sidebarAction("Refresh sessions"));
    await waitFor(() => expect(api.inspectKnownSessions).toHaveBeenCalledTimes(1));

    publish({ ...observed, last_seen_at_ms: last_seen_at_ms + 20_000 });
    rerender(<TerminalPage />);
    await act(async () => finish([{
      session_id: observed.session_id,
      session: { ...observed, name: "inspected", last_seen_at_ms: last_seen_at_ms + 10_000 },
      shell_state: null, error: null,
    }]));
    await screen.findByRole("button", { name: "~/work — inspected" });
    await waitFor(() => expect(api.updateWorkspace.mock.calls.slice(-1)[0]?.[1].sessions[0]).toMatchObject({
      name: "inspected", last_seen_at_ms: last_seen_at_ms + 20_000,
    }));
  });

  it("persists background attachment observations without selecting their tab", async () => {
    const saved = snapshot();
    saved.document.sessions.push({
      host_id: "test-id", session_id: "background-id", name: "background",
      last_known_cwd: null, last_known_cwd_display: null,
    });
    saved.document.tabs.push({ host_id: "test-id", session_id: "background-id" });
    api.loadWorkspace.mockResolvedValueOnce(saved);
    const { rerender } = render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    const backgroundTab = screen.getByRole("tab", { name: "background on test" });
    expect(backgroundTab.getAttribute("data-attachment-status")).toBe("saved");
    const last_seen_at_ms = Date.now() - 5_000;
    const terminal_size = { columns: 111, rows: 37, pixel_width: null, pixel_height: null };
    const session: SessionSummary = {
      ...restoreWorkspace(saved.document, hostSnapshot().document).sessions[1],
      terminal_size, terminal_size_known: true, last_seen_at_ms, status: "running",
    };
    attachment.states = [{
      ...attachment.state, phase: "attached", attachment_id: "background-attachment", session,
    } as AttachmentViewState];
    rerender(<TerminalPage />);
    expect(backgroundTab.getAttribute("data-attachment-status")).toBe("live");
    expect(backgroundTab.getAttribute("aria-selected")).toBe("false");
    expect(within(backgroundTab).getByText("Live")).toBeTruthy();
    await waitFor(() => expect(api.updateWorkspace.mock.calls.slice(-1)[0]?.[1].sessions[1]).toMatchObject({
      last_known_terminal_size: terminal_size, last_seen_at_ms,
    }));
    expect(api.updateWorkspace.mock.calls.slice(-1)[0]?.[1].active_tab).toMatchObject({ session_id: "known-id" });
    const savedAttachment = { host_id: "test-id", session_id: "background-id", resize_with_window: false };
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1].attached_tabs).toEqual([savedAttachment]));
    attachment.states = [{ ...attachment.states[0], resize_with_window: true }];
    rerender(<TerminalPage />);
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1].attached_tabs)
      .toEqual([{ ...savedAttachment, resize_with_window: true }]));
    attachment.states = [{ ...attachment.states[0], phase: "ended" }];
    rerender(<TerminalPage />);
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1].attached_tabs).toBeUndefined());
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  it("refreshes only remembered IDs and keeps missing sessions in the workspace", async () => {
    api.inspectKnownSessions.mockResolvedValue([
      {
        session_id: "known-id",
        session: null,
        shell_state: null,
        error: { code: "session_not_found", message: "gone" },
      },
    ]);
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    fireEvent.click(sidebarAction("Refresh sessions"));
    await waitFor(() =>
      expect(api.inspectKnownSessions).toHaveBeenCalledTimes(1),
    );
    expect(api.inspectKnownSessions.mock.calls[0]).toEqual([
      { kind: "ssh", destination: "test", host_id: "test-id", host_name: "test", method_id: "default" },
      ["known-id"],
    ]);
    const remembered = screen.getByRole("button", { name: "~/work — remembered" });
    await within(remembered).findByText("missing", { exact: false });
    expect(screen.getByRole("tab", { name: /on test$/ }).getAttribute("data-attachment-status")).toBe("missing");
    const missing = within(screen.getByRole("region", { name: "remembered" }));
    expect(missing.getByText("Session no longer exists")).toBeTruthy();
    expect(missing.getByText("Last known folder")).toBeTruthy();
    expect(missing.getByText("~/work")).toBeTruthy();
    expect(missing.queryByRole("button", { name: "Connect host" })).toBeNull();
    expect(screen.getByLabelText("Workspace status").textContent).toContain("Session missing");
    fireEvent.click(remembered);
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(attachment.reconnect).not.toHaveBeenCalled();
    fireEvent.click(missing.getByRole("button", { name: "Close tab" }));
    await screen.findByRole("region", { name: "Open a terminal" });
    expect(screen.getByRole("button", { name: "~/work — remembered" })).toBeTruthy();
    chooseSessionAction("remembered", "Remove from workspace…");
    expect(screen.getByRole("dialog").textContent).toContain("This removes the saved entry from this workspace.");
    expect(api.killSession).not.toHaveBeenCalled();
    expect(api.listSessions).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  it("copies the retained pane's own path without falling back to the workspace folder", async () => {
    const user = userEvent.setup();
    const write = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue(undefined);
    const { saved } = newTabWorkspace();
    saved.document.sessions[1].last_known_cwd = "/old";
    Object.assign(attachment.state, { phase: "ended", message: "Process exited" });
    render(<TerminalPage />);
    const tab = await screen.findByRole("tab", { name: "source on local", selected: true });
    fireEvent.contextMenu(tab);
    expect(screen.queryByRole("menuitem", { name: "New shell in this folder…" })).toBeNull();
    await user.click(screen.getByRole("menuitem", { name: "Copy last known folder path" }));
    expect(write).toHaveBeenCalledExactlyOnceWith("/source");
    expect(attachment.reconnect).not.toHaveBeenCalled();
  });

  it.each(["context menu", "button", "shortcut", "prefix"])("reviews a retained pane's own folder before starting a fresh shell in a separate tab (%s)", async (trigger) => {
    const { saved } = newTabWorkspace();
    saved.document.sessions[1].last_known_cwd = "/old";
    Object.assign(attachment.state, { phase: "ended", message: "Process exited" });
    api.createSession.mockResolvedValue(newSession());
    render(<TerminalPage />);
    const tab = await screen.findByRole("tab", { name: "source on local", selected: true });
    const connections = attachment.connect.mock.calls.length;
    const name = "New shell in last folder…";
    if (trigger === "context menu") {
      fireEvent.contextMenu(tab);
      fireEvent.click(screen.getByRole("menuitem", { name }));
    } else if (trigger === "button") {
      const strip = within(screen.getByRole("navigation", { name: "Workspace tabs" }));
      fireEvent.click(strip.getByRole("button", { name }));
    } else if (trigger === "prefix") {
      const terminal = screen.getByText("Terminal renderer");
      expect(fireEvent.keyDown(terminal, { key: "b", code: "KeyB", ctrlKey: true })).toBe(false);
      expect(screen.getByText(name).querySelector("kbd")?.textContent).toBe("C");
      expect(fireEvent.keyDown(terminal, { key: "c", code: "KeyC" })).toBe(false);
    } else nativeCommand(COMMAND_IDS.newTab);
    const dialog = within(screen.getByRole("dialog", { name: "New shell on Local" }));
    const directory = dialog.getByLabelText("Working directory");
    expect(directory).toHaveProperty("value", "/source");
    if (trigger === "prefix") {
      expect(fireEvent.keyDown(directory, { key: "c", code: "KeyC", repeat: true })).toBe(false);
      fireEvent.keyUp(directory, { key: "c", code: "KeyC" });
      expect(fireEvent.keyDown(directory, { key: "c", code: "KeyC" })).toBe(true);
    }
    expect(api.createSession).not.toHaveBeenCalled();
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
    expect(attachment.reconnect).not.toHaveBeenCalled();
    expect(attachment.handleInput).not.toHaveBeenCalled();
    fireEvent.change(directory, { target: { value: "/source/docs" } });
    fireEvent.click(dialog.getByRole("button", { name: "Create shell" }));
    const created = await screen.findByRole("tab", { name: "created-shell on local", selected: true });
    expect(screen.getAllByRole("tab").slice(1, 3)).toEqual([tab, created]);
    expect(api.createSession).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      target: { kind: "local" }, working_directory: "/source/docs",
    }));
    expect(attachment.reconnect).not.toHaveBeenCalled();
  });

  async function inspectEndedSession(status: "missing" | "exited", cwd: string | null) {
    const hosts = hostSnapshot();
    hosts.document.hosts[0].remote_info = remoteInfo;
    api.loadHosts.mockResolvedValue(hosts);
    const session = restoreWorkspace(snapshot().document, hosts.document).sessions[0];
    api.inspectKnownSessions.mockResolvedValueOnce([status === "missing" ? {
      session_id: session.session_id, session: null, shell_state: null,
      error: { code: "session_not_found", message: "gone" },
    } : {
      session_id: session.session_id, session: { ...session, status }, error: null,
      shell_state: {
        ...discoveredSessions(session.target).shell_states["known-id"],
        cwd, cwd_display: "~/Release notes",
      },
    }]);
    render(<TerminalPage />);
    const card = within(await screen.findByRole("region", { name: "remembered" }));
    fireEvent.click(sidebarAction("Refresh sessions"));
    await card.findByText(status === "missing" ? "Session no longer exists" : "Session exited");
    return card;
  }

  it.each([
    { status: "missing", cwd: "/work", display: "~/work" },
    { status: "exited", cwd: "/work/Release notes", display: "~/Release notes" },
  ] as const)("copies the last known folder of a $status session from its card, sidebar and tab without reconnecting", async ({ status, cwd, display }) => {
    const user = userEvent.setup();
    const write = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue(undefined);
    const card = await inspectEndedSession(status, cwd);
    const tab = screen.getByRole("tab", { selected: true });
    const name = "Copy last known folder path";
    expect(card.getByText(display).title).toBe(cwd);
    await user.click(card.getByRole("button", { name }));
    expect(await card.findByText("Copied")).toBeTruthy();

    for (const trigger of [screen.getByRole("button", { name: "Session actions for remembered" }), tab]) {
      if (trigger === tab) fireEvent.contextMenu(trigger);
      else fireEvent.click(trigger);
      const menu = within(screen.getByRole("menu"));
      expect(menu.queryByRole("menuitem", { name: "New shell in this folder…" })).toBeNull();
      await user.click(menu.getByRole("menuitem", { name }));
    }
    expect(write.mock.calls).toEqual([[cwd], [cwd], [cwd]]);
    expect(screen.getByRole("tab", { selected: true })).toBe(tab);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(api.inspectKnownSessions).toHaveBeenCalledOnce();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.createSession).not.toHaveBeenCalled();
    expect(api.killSession).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(attachment.reconnect).not.toHaveBeenCalled();
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it.each(["missing", "exited"] as const)("reviews a %s session's folder without connecting or changing the active tab", async (status) => {
    const user = userEvent.setup();
    const card = await inspectEndedSession(status, "/work/Release notes");
    const tab = screen.getByRole("tab", { selected: true });
    const name = "New shell in last folder…";
    const review = card.getByRole("button", { name });
    await user.click(review);
    expect(screen.getByLabelText("Working directory")).toHaveProperty("value", status === "missing" ? "/work" : "/work/Release notes");
    await user.keyboard("{Escape}");
    await waitFor(() => expect(document.activeElement).toBe(review));
    chooseSessionAction("remembered", name);
    expect(screen.getByLabelText("Working directory")).toHaveProperty("value", status === "missing" ? "/work" : "/work/Release notes");
    await user.keyboard("{Escape}");
    expect(screen.getByRole("tab", { selected: true })).toBe(tab);
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.createSession).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(attachment.reconnect).not.toHaveBeenCalled();
  });

  it.each([
    { status: "missing", cwd: "/work", trigger: "button" },
    { status: "exited", cwd: "/work/Release notes", trigger: "shortcut" },
  ] as const)("reviews the $status SSH tab's last folder through New Tab and restores focus on Escape ($trigger)", async ({ status, cwd, trigger }) => {
    const user = userEvent.setup();
    await inspectEndedSession(status, cwd);
    const strip = within(screen.getByRole("navigation", { name: "Workspace tabs" }));
    const tab = strip.getByRole("tab", { selected: true });
    const plus = strip.getByRole("button", { name: "New shell in last folder…" });
    expect(plus.getAttribute("aria-haspopup")).toBe("dialog");
    if (trigger === "shortcut") {
      tab.focus();
      nativeCommand(COMMAND_IDS.newTab);
    } else await user.click(plus);
    const dialog = within(screen.getByRole("dialog", { name: "New shell on test" }));
    const directory = dialog.getByLabelText("Working directory");
    expect(directory).toHaveProperty("value", cwd);
    await user.keyboard("{End}/draft");
    expect(directory).toHaveProperty("value", cwd + "/draft");
    await user.keyboard("{Escape}");
    await waitFor(() => expect(document.activeElement).toBe(trigger === "shortcut" ? tab : plus));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(strip.getByRole("tab", { selected: true })).toBe(tab);
    expect(api.inspectKnownSessions).toHaveBeenCalledOnce();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.createSession).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(attachment.reconnect).not.toHaveBeenCalled();
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it("does not copy or launch from a stale path after an exited shell reports only a folder label", async () => {
    const card = await inspectEndedSession("exited", null);
    expect(card.getByText("~/Release notes")).toBeTruthy();
    expect(card.queryByRole("button", { name: /Copy .*folder path/ })).toBeNull();
    expect(card.queryByRole("button", { name: "New shell in last folder…" })).toBeNull();
    const strip = within(screen.getByRole("navigation", { name: "Workspace tabs" }));
    expect(strip.queryByRole("button", { name: "New shell in last folder…" })).toBeNull();
    nativeCommand(COMMAND_IDS.newTab);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(api.createSession).not.toHaveBeenCalled();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(attachment.reconnect).not.toHaveBeenCalled();
    fireEvent.contextMenu(screen.getByRole("tab", { selected: true }));
    expect(screen.queryByRole("menuitem", { name: "New shell in last folder…" })).toBeNull();
    expect(screen.queryByRole("menuitem", { name: /Copy .*folder path/ })).toBeNull();
    expect(screen.queryByRole("menuitem", { name: "New shell in this folder…" })).toBeNull();
  });

  it("retires a remote timeout only after session inspection recovers, despite a live SSH master", async () => {
    const failure = { code: "remote_connection_timeout", message: "Timed out opening the remote ctmux service over SSH. Try again." };
    api.sshConnectionStatus.mockResolvedValue({ connected: true, manually_disconnected: false });
    api.inspectKnownSessions.mockRejectedValueOnce(failure);
    render(<TerminalPage />);
    await screen.findByRole("status", { name: "Host connection for test: SSH connected" });
    fireEvent.click(sidebarAction("Refresh sessions"));
    await waitFor(() => expect(api.inspectKnownSessions).toHaveBeenCalledOnce());
    const lookup_failed = screen.getByRole("status", { name: "Host connection for test: Session lookup failed" });
    expect(lookup_failed.getAttribute("data-connected")).toBe("true");
    expect(lookup_failed.getAttribute("data-tone")).toBe("warning");
    const log = screen.getByRole("log", { name: "Notifications" });
    expect(within(log).queryByRole("article")).toBeNull();
    const sidebar = screen.getByRole("complementary", { name: "ctmux sessions" });
    expect(within(sidebar).getByText(failure.message, { exact: false })).toBeTruthy();

    const known = restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0];
    api.inspectKnownSessions.mockResolvedValueOnce([{
      session_id: known.session_id, session: { ...known, status: "running" },
      shell_state: { shell_type: "zsh", cwd: "/work", running_command: null, prompt_phase: "idle", tui_hint: null, revision: "1", observed_sequence: "1" },
      error: null,
    }]);
    fireEvent.click(within(sidebar).getByRole("button", { name: "Retry host check" }));
    await waitFor(() => expect(within(sidebar).queryByText(failure.message, { exact: false })).toBeNull());
    expect(screen.getByRole("status", { name: "Host connection for test: SSH connected" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Notifications" }));
    const history = screen.getByRole("region", { name: "Notification center" });
    expect(within(history).getByText("No notifications")).toBeTruthy();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.disconnectSshHost).not.toHaveBeenCalled();
    expect(api.killSession).not.toHaveBeenCalled();
  });

  it("keeps unreachable sessions distinct from confirmed missing ones", async () => {
    api.inspectKnownSessions.mockRejectedValue({
      code: "ssh_authentication_required",
      message: "Authenticate first",
    });
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    fireEvent.click(sidebarAction("Refresh sessions"));
    const sidebar = screen.getByRole("complementary", { name: "ctmux sessions" });
    await within(sidebar).findByText("unreachable", { exact: false });
    expect(within(sidebar).getByText(/^Authenticate first/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Notifications" })).toBeTruthy();
    const log = screen.getByRole("log", { name: "Notifications" });
    expect(within(log).queryByRole("article")).toBeNull();
    expect(screen.queryByText("missing", { exact: false })).toBeNull();
    expect(api.killSession).not.toHaveBeenCalled();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.respondSshPrompt).not.toHaveBeenCalled();
    expect(screen.queryByRole("dialog")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Connect host" }));
    await waitFor(() => expect(api.probeSshHost).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ kind: "ssh", host_id: "test-id", destination: "test" }),
      expect.any(String),
      expect.any(Function),
    ));
  });

  it("accepts another sidebar session click while a remote attachment is pending", async () => {
    const saved = snapshot();
    saved.document.sessions.push({
      host_id: "local",
      session_id: "local-shell",
      name: "local-shell",
      last_known_cwd: null,
      last_known_cwd_display: null,
    });
    api.loadWorkspace.mockResolvedValue(saved);
    let finish_open!: () => void;
    attachment.connect.mockImplementationOnce(() => new Promise<void>((resolve) => {
      finish_open = resolve;
    }));
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    fireEvent.click(screen.getByRole("button", { name: "~/work — remembered" }));
    expect(attachment.connect).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole("button", { name: "Shell — local-shell" }));
    expect(attachment.connect).toHaveBeenCalledTimes(2);
    expect(attachment.connect).toHaveBeenLastCalledWith(
      expect.objectContaining({ session_id: "local-shell" }),
      expect.anything(),
    );
    await act(async () => { finish_open(); });
  });

  it.each([
    { control: "tab", host_id: "local" },
    { control: "sidebar", host_id: "local" },
    { control: "shortcut", host_id: "local" },
    { control: "tab", host_id: "local-wsl" },
  ])(
    "closes an attaching $host_id tab through $control after closing the preceding tab",
    async ({ control, host_id }) => {
      if (host_id === "local-wsl") vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32");
      const saved = snapshot();
      saved.document.sessions.push({
        host_id,
        session_id: "next-id",
        name: "next-local",
        last_known_cwd: null,
        last_known_cwd_display: null,
      });
      saved.document.tabs.push({ host_id, session_id: "next-id" });
      api.loadWorkspace.mockResolvedValue(saved);
      const restored = restoreWorkspace(saved.document, hostSnapshot().document);
      Object.assign(attachment.state, {
        phase: "attached",
        session: restored.tabs[0],
      });
      let finish_open!: () => void;
      const pending = new Promise<void>((resolve) => { finish_open = resolve; });
      attachment.connect.mockImplementationOnce((session: SessionSummary) => {
        Object.assign(attachment.state, { phase: "connecting", session });
        return pending;
      });
      attachment.detach.mockImplementationOnce(async () => {
        Object.assign(attachment.state, { phase: "idle", session: null });
        finish_open();
      });
      render(<TerminalPage />);
      await screen.findByRole("button", { name: "Close remembered tab" });
      fireEvent.click(screen.getByRole("button", { name: "Close remembered tab" }));
      await waitFor(() => expect(screen.queryByRole("button", { name: "Close remembered tab" })).toBeNull());
      expect(attachment.connect).toHaveBeenCalledOnce();
      expect(attachment.connect.mock.calls[0][0].target.kind).toBe(host_id === "local-wsl" ? "local_wsl" : "local");

      if (control === "shortcut") nativeCommand(COMMAND_IDS.disconnect);
      else if (control === "sidebar") chooseSessionAction("next-local", "Close tab");
      else fireEvent.click(screen.getByRole("button", { name: "Close next-local tab" }));
      try {
        await waitFor(() => expect(screen.queryByRole("button", { name: "Close next-local tab" })).toBeNull());
        expect(attachment.detach).toHaveBeenCalledOnce();
        expect(api.killSession).not.toHaveBeenCalled();
        await waitFor(() => {
          const document = api.updateWorkspace.mock.lastCall![1];
          expect(document.tabs).toEqual([]);
          expect(document.sessions).toHaveLength(2);
        });
      } finally {
        await act(async () => { finish_open(); });
      }
    },
  );

  it("removes workspace membership without terminating the daemon session", async () => {
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    chooseSessionAction("remembered", "Remove from workspace…");
    expect(screen.getByRole("dialog", { description: /remembered.*test.*closes the tab.*shell will keep running/ })).toBeTruthy();
    expect(attachment.detach).not.toHaveBeenCalled();
    fireEvent.click(
      screen.getByRole("button", { name: "Remove from workspace" }),
    );
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: "~/work — remembered" }),
      ).toBeNull(),
    );
    expect(api.killSession).not.toHaveBeenCalled();
    expect(api.listSessions).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();
    await waitFor(() => {
      const latest =
        api.updateWorkspace.mock.calls[
          api.updateWorkspace.mock.calls.length - 1
        ][1];
      expect(latest.sessions).toEqual([]);
      expect(latest.tabs).toEqual([]);
    });
  });

  it("keeps a detached tab's session known and only explicit termination calls kill", async () => {
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    chooseSessionAction("remembered", "Close tab");
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "Connect host" })).toBeNull(),
    );
    expect(
      screen.getByRole("button", { name: "~/work — remembered" }),
    ).toBeTruthy();
    expect(api.killSession).not.toHaveBeenCalled();
    chooseSessionAction("remembered", "Terminate session…");
    fireEvent.click(screen.getByRole("button", { name: "Terminate session" }));
    await waitFor(() =>
      expect(api.killSession).toHaveBeenCalledExactlyOnceWith({
        target: { kind: "ssh", destination: "test", host_id: "test-id", host_name: "test", method_id: "default" },
        session_id: "known-id",
      }),
    );
  });

  it("saves a newly created local session before attachment, then reconnects it on relaunch", async () => {
    const created = {
      target: { kind: "local" as const },
      session_id: "new-local",
      name: "new-shell",
      status: "running" as const,
      next_sequence: "0",
      terminal_size: {
        columns: 80,
        rows: 24,
        pixel_width: null,
        pixel_height: null,
      },
    };
    api.createSession.mockResolvedValue(created);
    let disk = snapshot();
    api.updateWorkspace.mockImplementation(
      async (_revision: string | null, document: WorkspaceDocument) => {
        disk = { revision: crypto.randomUUID(), document };
        return disk;
      },
    );
    let release!: () => void;
    api.updateWorkspace.mockImplementationOnce(
      (_revision: string | null, document: WorkspaceDocument) =>
        new Promise((resolve) => {
          release = () => {
            disk = { revision: "created", document };
            resolve(disk);
          };
        }),
    );
    const first = render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    fireEvent.click(sidebarAction("New shell"));
    fireEvent.click(screen.getByRole("option", { name: "Local" }));
    fireEvent.click(screen.getByRole("button", { name: "Create shell" }));
    await waitFor(() => expect(api.updateWorkspace).toHaveBeenCalledOnce());
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(api.updateWorkspace.mock.calls[0][1].sessions).toHaveLength(2);
    await act(async () => release());
    await waitFor(() =>
      expect(attachment.connect).toHaveBeenCalledExactlyOnceWith(created, {
        resize_with_window: true,
      }),
    );
    await waitFor(() =>
      expect(disk.document.active_tab).toEqual({
        kind: "session",
        host_id: "local",
        session_id: "new-local",
      }),
    );
    expect(disk.document.attached_tabs).toBeUndefined();
    attachment.states = [{
      ...attachment.state, phase: "attached", session: created, resize_with_window: true,
    } as AttachmentViewState];
    first.rerender(<TerminalPage />);
    await waitFor(() => expect(disk.document.attached_tabs).toEqual([
      { host_id: "local", session_id: "new-local", resize_with_window: true },
    ]));
    first.unmount();
    attachment.states = [];
    attachment.connect.mockClear();
    api.loadWorkspace.mockResolvedValue(disk);
    render(<TerminalPage />);
    await waitFor(() => expect(attachment.connect).toHaveBeenCalledOnce());
    expect(
      screen.getByRole("button", { name: "Shell — new-shell" }),
    ).toBeTruthy();
    expect(attachment.connect.mock.calls[0][0]).toMatchObject({
      session_id: "new-local",
      target: { kind: "local" },
    });
    expect(attachment.connect.mock.calls[0][1]).toEqual({
      resize_with_window: true, resize_control: true, exact_session_id: true,
    });
    expect(api.listSessions).not.toHaveBeenCalled();
  });

  it.each([
    ["New Shell", "New shell — Choose a host"],
    ["Add existing session", "Add existing session — host"],
  ])("opens %s from the tab bar without a working directory or sidebar", async (action, title) => {
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    fireEvent.click(screen.getByRole("button", { name: "Hide sidebar" }));
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "New tab in current folder" }).disabled).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "More tab options" }));
    expect(screen.getByRole<HTMLButtonElement>("menuitem", { name: "Reopen Closed Tab" }).disabled).toBe(true);
    fireEvent.click(screen.getByRole("menuitem", { name: action }));
    await screen.findByRole("dialog", { name: title });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(api.createSession).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(api.probeSshHost).not.toHaveBeenCalled();
  });

  it.each([
    ["Local", "shortcut"], ["test", "shortcut"],
    ["Local", "button"], ["test", "button"],
  ])("offers a blank folder on a live %s shell without a reported path (%s)", async (host, trigger) => {
    const user = userEvent.setup();
    if (host === "Local") {
      newTabWorkspace();
      attachment.state.shell_state = null;
    } else {
      const hosts = hostSnapshot();
      hosts.document.hosts[0].remote_info = remoteInfo;
      api.loadHosts.mockResolvedValue(hosts);
      const [session] = restoreWorkspace(snapshot().document, hosts.document).sessions;
      Object.assign(attachment.state, { phase: "attached", session });
    }
    render(<TerminalPage />);
    const plus = await screen.findByRole<HTMLButtonElement>("button", { name: `New shell on ${host}…` });
    const current = screen.getByRole("tab", { selected: true });
    const pane = screen.getByText("Terminal renderer").closest<HTMLElement>(".view-pane")!;
    const connections = attachment.connect.mock.calls.length;
    expect(plus.getAttribute("aria-haspopup")).toBe("dialog");
    expect(plus.title).not.toMatch(/\/(source|work)/);
    pane.focus();
    if (trigger === "shortcut") shortcut("KeyT", detectShortcutPlatform() !== "macos");
    else fireEvent.click(plus);
    const dialog = within(screen.getByRole("dialog", { name: `New shell on ${host}` }));
    const directory = dialog.getByLabelText("Working directory");
    expect(document.activeElement).toBe(directory);
    expect(directory).toHaveProperty("value", "");
    await user.keyboard("{Escape}");
    await waitFor(() => expect(document.activeElement).toBe(trigger === "shortcut" ? pane : plus));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByRole("tab", { selected: true })).toBe(current);
    expect(api.createSession).not.toHaveBeenCalled();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(attachment.handleInput).not.toHaveBeenCalled();
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
  });

  it("creates a shell in the home folder beside its source only after confirming the blank path", async () => {
    const { saved } = newTabWorkspace();
    attachment.state.shell_state = null;
    const created = newSession();
    api.createSession.mockResolvedValue(created);
    render(<TerminalPage />);
    fireEvent.click(await screen.findByRole("button", { name: "New shell on Local…" }));
    const dialog = within(screen.getByRole("dialog", { name: "New shell on Local" }));
    expect(dialog.getByLabelText("Working directory")).toHaveProperty("value", "");
    expect(api.createSession).not.toHaveBeenCalled();
    fireEvent.click(dialog.getByRole("button", { name: "Create shell" }));
    const tab = await screen.findByRole("tab", { name: "created-shell on local", selected: true });
    expect(api.createSession).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      target: { kind: "local" }, working_directory: null,
    }));
    expect(screen.getAllByRole("tab")[2]).toBe(tab);
    expect(localSidebarNames()).toEqual(["first", "source", "created-shell", "last"]);
    await waitFor(() => expect(api.updateWorkspace).toHaveBeenCalledWith(expect.anything(), expect.objectContaining({
      tabs: [...saved.document.tabs.slice(0, 2), { kind: "session", host_id: "local", session_id: created.session_id },
        ...saved.document.tabs.slice(2)],
    })));
  });

  it.each(["shortcut", "button"])("reviews the saved tab's folder without a sidebar or SSH connection (%s)", async (trigger) => {
    const user = userEvent.setup();
    const hosts = hostSnapshot();
    hosts.document.hosts[0].remote_info = remoteInfo;
    api.loadHosts.mockResolvedValue(hosts);
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: false });
    render(<TerminalPage />);
    const active = await screen.findByRole("tab", { name: "remembered on test", selected: true });
    fireEvent.click(screen.getByRole("button", { name: "Hide sidebar" }));
    const plus = screen.getByRole<HTMLButtonElement>("button", { name: "New shell in saved folder…" });
    expect(plus.getAttribute("aria-haspopup")).toBe("dialog");
    const hint = [plus.title, plus.getAttribute("aria-description")].join(" ");
    expect(hint).toContain("test");
    expect(hint).toContain("~/work");
    if (trigger === "shortcut") {
      active.focus();
      nativeCommand(COMMAND_IDS.newTab);
    } else {
      plus.focus();
      await user.keyboard("{Enter}");
    }
    const dialog = within(screen.getByRole("dialog", { name: "New shell on test" }));
    const directory = dialog.getByLabelText("Working directory");
    expect(document.activeElement).toBe(directory);
    expect(directory).toHaveProperty("value", "/work");
    await user.keyboard("{End}/draft");
    expect(directory).toHaveProperty("value", "/work/draft");
    await user.keyboard("{Escape}");
    await waitFor(() => expect(document.activeElement).toBe(trigger === "shortcut" ? active : plus));
    expect(screen.getAllByRole("tab")).toEqual([active]);
    expect(screen.getByRole("tab", { selected: true })).toBe(active);
    expect(screen.getByRole("button", { name: "Show sidebar" })).toBeTruthy();
    expect(api.createSession).not.toHaveBeenCalled();
    expectNoSshActivation();
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it.each(["shortcut", "button"])("opens a blank picker on a saved SSH host without using a label or previous draft (%s)", async (trigger) => {
    const user = userEvent.setup();
    const hosts = hostSnapshot();
    hosts.document.hosts[0].remote_info = remoteInfo;
    api.loadHosts.mockResolvedValue(hosts);
    const saved = snapshot();
    saved.document.sessions.push({
      host_id: "test-id", session_id: "next", name: "next", last_known_cwd: null, last_known_cwd_display: "~/display-only",
    });
    saved.document.tabs.push({ kind: "session", host_id: "test-id", session_id: "next" });
    api.loadWorkspace.mockResolvedValue(saved);
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: false });
    render(<TerminalPage />);
    const previous = await screen.findByRole("tab", { name: "remembered on test", selected: true });
    await user.click(screen.getByRole("button", { name: "New shell in saved folder…" }));
    expect(screen.getByLabelText("Working directory")).toHaveProperty("value", "/work");
    await user.keyboard("{End}/draft{Escape}");
    previous.focus();
    await user.keyboard("{ArrowRight}");
    const active = screen.getByRole("tab", { name: "next on test", selected: true });
    const plus = screen.getByRole("button", { name: "New shell on test…" });
    expect(plus.title).not.toMatch(/display-only|work|draft/);
    if (trigger === "shortcut") shortcut("KeyT", detectShortcutPlatform() !== "macos");
    else await user.click(plus);
    const dialog = within(screen.getByRole("dialog", { name: "New shell on test" }));
    const directory = dialog.getByLabelText("Working directory");
    expect(document.activeElement).toBe(directory);
    expect(directory).toHaveProperty("value", "");
    await user.keyboard("/different{Escape}");
    await waitFor(() => expect(document.activeElement).toBe(trigger === "shortcut" ? active : plus));
    expect(screen.getByRole("tab", { selected: true })).toBe(active);
    expectNoSshActivation();
    expect(api.createSession).not.toHaveBeenCalled();
    expect(attachment.handleInput).not.toHaveBeenCalled();
  });

  it("creates a local shell beside the saved tab with the chosen path only after confirmation", async () => {
    const user = userEvent.setup();
    const saved = snapshot();
    for (const name of ["scratch", "other"]) {
      saved.document.sessions.push({
        host_id: "local", session_id: name, name, last_known_cwd: null, last_known_cwd_display: null,
      });
      saved.document.tabs.push({ kind: "session", host_id: "local", session_id: name });
    }
    api.loadWorkspace.mockResolvedValue(saved);
    api.createSession.mockResolvedValue(newSession());
    render(<TerminalPage />);
    (await screen.findByRole("tab", { name: "remembered on test", selected: true })).focus();
    await user.keyboard("{ArrowRight}");
    const active = screen.getByRole("tab", { name: "scratch on local", selected: true });
    nativeCommand(COMMAND_IDS.newTab);
    const dialog = within(screen.getByRole("dialog", { name: "New shell on Local" }));
    expect(dialog.getByLabelText("Working directory")).toHaveProperty("value", "");
    expect(api.createSession).not.toHaveBeenCalled();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
    await user.keyboard("/workspace/next{Enter}");
    const created = await screen.findByRole("tab", { name: "created-shell on local", selected: true });
    expect(api.createSession).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      target: { kind: "local" }, working_directory: "/workspace/next",
    }));
    expect(screen.getAllByRole("tab").slice(1, 3)).toEqual([active, created]);
  });

  it.each(["unverified", "unavailable", "connecting", "utility page"])("does not launch from an unusable or hidden saved tab (%s)", async (state) => {
    const hosts = hostSnapshot();
    const saved = snapshot();
    if (state !== "unverified") hosts.document.hosts[0].remote_info = remoteInfo;
    if (state === "unavailable") hosts.document.hosts[0].connection_methods[0].ssh_config_alias = "removed-alias";
    if (state === "unverified" || state === "unavailable") saved.document.sessions[0].last_known_cwd = null;
    api.loadWorkspace.mockResolvedValue(saved);
    api.loadHosts.mockResolvedValue(hosts);
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: false });
    const page = render(<TerminalPage />);
    await screen.findByRole("region", { name: "remembered" });
    if (state === "connecting") {
      const session = restoreWorkspace(saved.document, hosts.document).sessions[0];
      Object.assign(attachment.state, { phase: "connecting", session });
      page.rerender(<TerminalPage />);
    } else if (state === "utility page") {
      nativeCommand(COMMAND_IDS.about);
      await screen.findByRole("heading", { name: "About ctmux" });
    }
    const plus = screen.getByRole<HTMLButtonElement>("button", { name: "New tab in current folder" });
    expect(plus.disabled).toBe(true);
    expect(plus.title).not.toContain("~/work");
    fireEvent.click(plus);
    nativeCommand(COMMAND_IDS.newTab);
    expectNoSshActivation();
    expect(api.createSession).not.toHaveBeenCalled();
  });

  it.each(["other host", "other session", "disconnected"])("withholds the previous folder during a tab change (%s)", async (transition) => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
    const { source } = newTabWorkspace();
    const page = render(<TerminalPage />);
    const add = await screen.findByRole<HTMLButtonElement>("button", { name: "New tab in current folder" });
    await waitFor(() => expect(add.disabled).toBe(false));
    const remote = restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0];
    Object.assign(attachment.state, {
      session: transition === "other host" ? { ...source, target: remote.target }
        : transition === "other session" ? { ...source, session_id: "first" } : source,
      phase: transition === "disconnected" ? "disconnected" : "attached",
    });
    page.rerender(<TerminalPage />);
    expect(add.disabled).toBe(true);
    expect(screen.queryByRole("button", { name: /^New shell on .+…$/ })).toBeNull();
    expect(add.title).not.toContain("/source");
    await waitFor(() => expect(api.syncCommandMenu).toHaveBeenLastCalledWith(expect.arrayContaining([
      expect.objectContaining({ command_id: COMMAND_IDS.newTab, enabled: false }),
    ]), expect.anything()));
    fireEvent.click(add);
    nativeCommand(COMMAND_IDS.newTab);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.createSession).not.toHaveBeenCalled();
  });

  it.each([
    { target: LOCAL_WSL_TARGET, cwd: "/home/me/Release notes", shell: undefined },
    { target: LOCAL_TARGET, cwd: "/home/me/Release notes", shell: "wsl" },
    { target: LOCAL_TARGET, cwd: "C:\\work", shell: undefined },
    { target: LOCAL_TARGET, cwd: "//server/share", shell: undefined },
  ])("opens a new $target.kind tab in the reported folder ($cwd)", async ({ target, cwd, shell }) => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32");
    newTabWorkspace(target);
    Object.assign(attachment.state.shell_state!, { cwd, cwd_display: "~/display only" });
    api.createSession.mockResolvedValue(newSession(target));
    render(<TerminalPage />);
    const add = await screen.findByRole<HTMLButtonElement>("button", { name: "New tab in current folder" });
    await waitFor(() => expect(add.disabled).toBe(false));
    fireEvent.click(add);
    await waitFor(() => expect(api.createSession).toHaveBeenCalledTimes(1));
    const [request] = api.createSession.mock.calls[0];
    expect(request.target).toEqual(target);
    expect(request.working_directory).toBe(cwd);
    expect(request.shell).toBe(shell);
  });

  it.each(["shortcut", "button"])("opens the tab and sidebar row after their source and restores both orders (%s)", async (trigger) => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
    const { saved } = newTabWorkspace();
    const manual = trigger === "shortcut";
    if (manual) window.localStorage.setItem("ctmux.desktop.sidebar_order", JSON.stringify({
      local: ["last", "source", "first"],
    }));
    const expected_rows = manual ? ["last", "source", "created-shell", "first"]
      : ["first", "source", "created-shell", "last"];
    const created = newSession();
    api.createSession.mockResolvedValue(created);
    let disk = saved;
    api.updateWorkspace.mockImplementation(async (_revision: string | null, document: WorkspaceDocument) => {
      disk = { revision: crypto.randomUUID(), document };
      return disk;
    });
    const rendered = render(<TerminalPage />);
    await waitFor(() => expect(api.syncCommandMenu).toHaveBeenLastCalledWith(expect.arrayContaining([
      expect.objectContaining({ command_id: COMMAND_IDS.newTab, enabled: true }),
    ]), expect.objectContaining({ commands: "Commands" })));
    const add = screen.getByRole("button", { name: "New tab in current folder" });
    expect(add.title).toContain("~/source");
    if (trigger === "shortcut") nativeCommand(COMMAND_IDS.newTab);
    else fireEvent.click(add);

    const expected_tabs = [
      ...saved.document.tabs.slice(0, 2),
      { kind: "session", host_id: "local", session_id: created.session_id },
      ...saved.document.tabs.slice(2),
    ];
    await waitFor(() => expect(disk.document.tabs).toEqual(expected_tabs));
    expect(localSidebarNames()).toEqual(expected_rows);
    expect(api.createSession).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      target: { kind: "local" }, working_directory: "/source",
    }));
    expect(screen.getAllByRole("tab").map((tab) => tab.getAttribute("aria-label"))).toEqual([
      "first on local", "source on local", "created-shell on local", "Saved task on Local", "last on local",
    ]);
    expect(screen.getByRole("tab", { name: "created-shell on local" }).getAttribute("aria-selected")).toBe("true");
    expect(disk.document.active_tab).toEqual({ kind: "session", host_id: "local", session_id: created.session_id });
    expect(disk.document.sessions).toContainEqual(expect.objectContaining({
      session_id: created.session_id, last_known_cwd: "/source", last_known_cwd_display: "~/source",
    }));

    rendered.unmount();
    api.loadWorkspace.mockResolvedValue(disk);
    render(<TerminalPage />);
    const restored = await screen.findByRole("tab", { name: "created-shell on local" });
    expect(localSidebarNames()).toEqual(expected_rows);
    expect(restored.getAttribute("aria-description")).toContain("~/source");
    expect(screen.getAllByRole("tab").map((tab) => tab.getAttribute("aria-label"))).toEqual([
      "first on local", "source on local", "created-shell on local", "Saved task on Local", "last on local",
    ]);
  });

  it("moves the active shell across a task and restores the order without changing its selection", async () => {
    const { saved } = newTabWorkspace();
    let disk = saved;
    api.updateWorkspace.mockImplementation(async (_revision: string | null, document: WorkspaceDocument) => {
      disk = { revision: crypto.randomUUID(), document };
      return disk;
    });
    const rendered = render(<TerminalPage />);
    await waitFor(() => expect(api.syncCommandMenu).toHaveBeenLastCalledWith(expect.arrayContaining([
      expect.objectContaining({ command_id: COMMAND_IDS.moveTabRight, enabled: true }),
    ]), expect.objectContaining({ commands: "Commands" })));
    const connection_count = attachment.connect.mock.calls.length;

    nativeCommand(COMMAND_IDS.moveTabRight);
    const [first, source, task, last] = saved.document.tabs;
    await waitFor(() => expect(disk.document.tabs).toEqual([first, task, source, last]));
    expect(disk.document.active_tab).toEqual(saved.document.active_tab);
    expect(attachment.connect).toHaveBeenCalledTimes(connection_count);
    expect(attachment.detach).not.toHaveBeenCalled();

    rendered.unmount();
    api.loadWorkspace.mockResolvedValue(disk);
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "source on local", selected: true });
    expect(screen.getAllByRole("tab").map((tab) => tab.getAttribute("aria-label"))).toEqual([
      "first on local", "Saved task on Local", "source on local", "last on local",
    ]);
  });

  it("pins the selected shell from the palette and keeps move commands within its group", async () => {
    const { saved } = newTabWorkspace();
    const [first, source, task, last] = saved.document.tabs;
    render(<TerminalPage />);
    const selected = await screen.findByRole("tab", { name: "source on local", selected: true });
    const waitForCommands = (pinned: boolean, move_right: boolean) =>
      waitFor(() => expect(api.syncCommandMenu).toHaveBeenLastCalledWith(expect.arrayContaining([
        expect.objectContaining({ command_id: COMMAND_IDS.pinTab, enabled: !pinned }),
        expect.objectContaining({ command_id: COMMAND_IDS.unpinTab, enabled: pinned }),
        expect.objectContaining({ command_id: COMMAND_IDS.moveTabRight, enabled: move_right }),
      ]), expect.objectContaining({ commands: "Commands" })));
    await waitForCommands(false, true);
    const connection_count = attachment.connect.mock.calls.length;

    shortcut("KeyP");
    fireEvent.change(screen.getByRole("combobox", { name: "Search commands" }), { target: { value: "Pin Tab" } });
    fireEvent.click(screen.getByRole("option", { name: /Pin Tab/ }));
    await waitForCommands(true, false);
    nativeCommand(COMMAND_IDS.moveTabRight);
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: [source, first, task, last], pinned_tabs: [source], active_tab: source,
    }));
    expect(selected.parentElement?.getAttribute("data-pinned")).toBe("true");
    expect(screen.getAllByRole("tab")[0]).toBe(selected);

    nativeCommand(COMMAND_IDS.unpinTab);
    await waitForCommands(false, true);
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1].pinned_tabs).toBeUndefined());
    expect(api.updateWorkspace.mock.lastCall?.[1].active_tab).toEqual(source);
    expect(selected.parentElement?.hasAttribute("data-pinned")).toBe(false);
    expect(screen.getByRole("tab", { selected: true })).toBe(selected);
    expect(attachment.connect).toHaveBeenCalledTimes(connection_count);
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it("pins and unpins a same-ID remote tab from Sessions without leaving the local shell or connecting", async () => {
    const { saved, source } = newTabWorkspace();
    const remote = { kind: "session", host_id: "test-id", session_id: source.session_id } as const;
    const tab_order = [...saved.document.tabs];
    saved.document.sessions.push({ ...saved.document.sessions[1], host_id: remote.host_id });
    saved.document.tabs.push(remote);
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: false });
    render(<TerminalPage />);
    const active = await screen.findByRole("tab", { name: "source on local", selected: true });
    const background = screen.getByRole("tab", { name: "source on test", selected: false });
    const connections = attachment.connect.mock.calls.length;
    const group = within(screen.getByRole("region", { name: "test sessions" }));
    const trigger = group.getByRole("button", { name: "Session actions for source" });
    fireEvent.click(trigger);
    fireEvent.click(screen.getByRole("menuitem", { name: "Pin tab" }));
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: [remote, ...tab_order], pinned_tabs: [remote], active_tab: saved.document.active_tab,
    }));
    expect(screen.getAllByRole("tab")[0]).toBe(background);
    expect(background.parentElement?.getAttribute("data-pinned")).toBe("true");
    expect(active.parentElement?.hasAttribute("data-pinned")).toBe(false);
    expect(document.activeElement).toBe(trigger);

    fireEvent.click(trigger);
    fireEvent.click(screen.getByRole("menuitem", { name: "Unpin tab" }));
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1].pinned_tabs).toBeUndefined());
    expect(background.parentElement?.hasAttribute("data-pinned")).toBe(false);
    expect(screen.getByRole("tab", { selected: true })).toBe(active);
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it("follows the visible pinned order from a shell to a task and then to the next local shell", async () => {
    const { saved } = newTabWorkspace();
    const [first, source, task, last] = saved.document.tabs;
    saved.document.pinned_tabs = [source, task];
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "source on local", selected: true });
    expect(screen.getAllByRole("tab").map((tab) => tab.getAttribute("aria-label"))).toEqual([
      "source on local", "Saved task on Local", "first on local", "last on local",
    ]);
    attachment.connect.mockClear();

    fireEvent.click(screen.getByRole("button", { name: "Close source tab" }));
    await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: [task, first, last], pinned_tabs: [task], active_tab: task,
    }));
    expect(attachment.connect).not.toHaveBeenCalled();

    nativeCommand(COMMAND_IDS.disconnect);
    await screen.findByRole("tab", { name: "first on local", selected: true });
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: [first, last], active_tab: first,
    }));
    expect(attachment.connect).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ session_id: "first" }), expect.objectContaining({ exact_session_id: true }),
    );
    expect(api.killSession).not.toHaveBeenCalled();
  });

  it("selects the left neighbor at the end of the strip and reuses its live SSH attachment", async () => {
    const { saved } = newTabWorkspace();
    const [, source, task] = saved.document.tabs;
    const remote = snapshot().document;
    saved.document.sessions.push(remote.sessions[0]);
    saved.document.tabs = [remote.tabs[0], task, source];
    const remote_key = sessionKey(restoreWorkspace(remote, hostSnapshot().document).tabs[0]);
    attachment.session_keys.add(remote_key);
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "source on local", selected: true });
    attachment.connect.mockClear();

    fireEvent.click(screen.getByRole("button", { name: "Close source tab" }));
    await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    fireEvent.click(screen.getByRole("button", { name: "Close Saved task tab" }));
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    expect(attachment.selectExisting).toHaveBeenCalledWith(remote_key);
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(attachment.reconnect).not.toHaveBeenCalled();
  });

  it("leaves a saved SSH neighbor disconnected when the active task closes, then shows the empty canvas", async () => {
    const saved = snapshot();
    const task = { kind: "task", host_id: "local", task_id: "job" } as const;
    saved.document.task_references = [{ host_id: "local", task_id: "job", definition_id: null, applied_revision: null, is_default: false }];
    saved.document.tabs.unshift(task);
    saved.document.active_tab = task;
    api.loadWorkspace.mockResolvedValue(saved);
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: false });
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "Saved task on Local", selected: true });

    fireEvent.click(screen.getByRole("button", { name: "Close Saved task tab" }));
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    expect(screen.getByRole("button", { name: "Connect host" })).toBeTruthy();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(attachment.reconnect).not.toHaveBeenCalled();
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.inspectKnownSessions).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Close remembered tab" }));
    await screen.findByRole("region", { name: "Open a terminal" });
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({ tabs: [], active_tab: null }));
    expect(api.killSession).not.toHaveBeenCalled();
  });

  it("keeps the newly selected attachment when an earlier shell close finishes in the background", async () => {
    const { saved } = newTabWorkspace();
    const [first, , task, last] = saved.document.tabs;
    let finish!: () => void;
    api.sessionCache.mockImplementationOnce(() => new Promise<void>((resolve) => { finish = resolve; }));
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "source on local", selected: true });
    fireEvent.click(screen.getByRole("button", { name: "Close source tab" }));
    await waitFor(() => expect(finish).toBeTypeOf("function"));
    fireEvent.click(screen.getByRole("tab", { name: "last on local" }));
    await screen.findByRole("tab", { name: "last on local", selected: true });
    const connections = attachment.connect.mock.calls.length;

    await act(async () => finish());
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: [first, task, last], active_tab: last,
    }));
    expect(screen.getByRole("tab", { name: "last on local", selected: true })).toBeTruthy();
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
    expect(attachment.selectExisting).not.toHaveBeenCalled();
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it.each([
    [/^New shell$/i, "New shell — Choose a host"],
    [/^Add existing session$/i, "Add existing session — host"],
  ] as const)("restores the empty workspace action after cancelling %s", async (name, title) => {
    const saved = snapshot();
    saved.document.tabs = [];
    saved.document.active_tab = null;
    api.loadWorkspace.mockResolvedValue(saved);
    render(<TerminalPage />);
    const start = within(await screen.findByRole("region", { name: "Open a terminal" }));
    const button = start.getByRole("button", { name });
    // A pointer click in WebKit leaves focus on the previous control.
    start.getByRole("button", { name: "Archived sessions" }).focus();
    fireEvent.click(button);
    const dialog = await screen.findByRole("dialog", { name: title });
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(button));
    expect(api.createSession).not.toHaveBeenCalled();
    expect(api.listSessions).not.toHaveBeenCalled();
    expectNoSshActivation();
  });

  it.each(["shortcut", "button"])("opens the host chooser after the last tab closes and restores focus on Escape (%s)", async (trigger) => {
    render(<TerminalPage />);
    fireEvent.click(await screen.findByRole("button", { name: "Close remembered tab" }));
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({ tabs: [], active_tab: null }));
    const saves = api.updateWorkspace.mock.calls.length;
    const strip = within(screen.getByRole("navigation", { name: "Workspace tabs" }));
    const plus = strip.getByRole("button", { name: "New shell" });
    const options = strip.getByRole("button", { name: "More tab options" });
    options.focus();
    if (trigger === "shortcut") shortcut("KeyT", detectShortcutPlatform() !== "macos");
    else fireEvent.click(plus);
    const dialog = await screen.findByRole("dialog", { name: "New shell — Choose a host" });
    expect(within(dialog).getByRole("option", { name: "Local", selected: true })).toBeTruthy();
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(trigger === "shortcut" ? options : plus));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(api.updateWorkspace).toHaveBeenCalledTimes(saves);
    expect(api.probeSshHost).not.toHaveBeenCalled();
    expect(api.createSession).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  it("keeps the reopen menu within keyboard reach after closing the last tab", async () => {
    render(<TerminalPage />);
    const tab = await screen.findByRole("tab", { name: "remembered on test", selected: true });
    fireEvent.keyDown(tab, { key: "ContextMenu" });
    fireEvent.click(screen.getByRole("menuitem", { name: "Close tab" }));
    await screen.findByRole("region", { name: "Open a terminal" });
    await waitForReopen(true);
    const options = screen.getByRole("button", { name: "More tab options" });
    expect(document.activeElement).toBe(options);
    fireEvent.keyDown(options, { key: "ArrowUp" });
    expect(document.activeElement).toBe(screen.getByRole("menuitem", { name: "Reopen Closed Tab" }));
    expect(api.killSession).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  function closeFromTabMenu(name: string) {
    fireEvent.contextMenu(screen.getByRole("tab", { name, selected: false }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Close tab" }));
    expect(screen.queryByRole("menu")).toBeNull();
  }

  function middleClickBackgroundTab(target: HTMLElement) {
    const active = screen.getByRole("tab", { selected: true });
    active.focus();
    expect(fireEvent.mouseDown(target, { button: 1 })).toBe(false);
    expect(document.activeElement).toBe(active);
    fireEvent(target, new MouseEvent("auxclick", { button: 1, bubbles: true, cancelable: true }));
    expect(document.activeElement).toBe(active);
    expect(screen.queryByRole("menu")).toBeNull();
  }

  it.each(["menu", "middle click", "sidebar middle click"])("closes only the targeted background tab when hosts share a session ID (%s)", async (trigger) => {
    const { saved, source } = newTabWorkspace();
    const remote = { kind: "session", host_id: "test-id", session_id: source.session_id } as const;
    const original_tabs = saved.document.tabs;
    saved.document.sessions.push({ ...saved.document.sessions[1], host_id: remote.host_id });
    saved.document.tabs = [...original_tabs, remote];
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: false });
    render(<TerminalPage />);
    const active = await screen.findByRole("tab", { name: "source on local", selected: true });
    const connections = attachment.connect.mock.calls.length;

    if (trigger === "menu") closeFromTabMenu("source on test");
    else middleClickBackgroundTab(trigger === "sidebar middle click"
      ? within(screen.getByRole("region", { name: "test sessions" })).getByRole("button", { name: /— source$/ })
      : screen.getByRole("tab", { name: "source on test", selected: false }));
    await waitForReopen(true);
    expect(document.activeElement).toBe(active);
    expect(screen.getByRole("tab", { selected: true })).toBe(active);
    expect(screen.queryByRole("tab", { name: "source on test" })).toBeNull();
    expect(api.sessionCache).toHaveBeenCalledWith(expect.objectContaining({
      kind: "archive", host_key: "host:test-id", session_id: source.session_id, target: undefined,
    }));
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: original_tabs, active_tab: saved.document.active_tab,
      sessions: expect.arrayContaining([expect.objectContaining({ host_id: remote.host_id, session_id: remote.session_id })]),
    }));
    expect(attachment.detach).not.toHaveBeenCalled();
    expect(attachment.selectExisting).not.toHaveBeenCalled();
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
    expect(api.killSession).not.toHaveBeenCalled();

    nativeCommand(COMMAND_IDS.reopenClosedTab);
    await screen.findByRole("tab", { name: "source on test", selected: true });
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: saved.document.tabs, active_tab: remote,
    }));
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
    expect(api.createSession).not.toHaveBeenCalled();
  });

  it.each(["row", "Open tab"])("restores a pinned shell in place and attaches when reopened from Sessions (%s)", async (trigger) => {
    const { saved } = newTabWorkspace();
    const [first, source] = saved.document.tabs;
    saved.document.pinned_tabs = [first, source];
    render(<TerminalPage />);
    fireEvent.click(await screen.findByRole("button", { name: "Close first tab" }));
    await waitForReopen(true);
    expect(attachment.connect).not.toHaveBeenCalled();

    if (trigger === "row") fireEvent.click(screen.getByRole("button", { name: / — first$/ }));
    else chooseSessionAction("first", "Open tab");
    const reopened = await screen.findByRole("tab", { name: "first on local", selected: true });
    expect(screen.getAllByRole("tab")[0]).toBe(reopened);
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: saved.document.tabs, pinned_tabs: [first, source], active_tab: first,
    }));
    expect(attachment.connect).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ session_id: "first", target: { kind: "local" } }),
      expect.objectContaining({ exact_session_id: true }),
    );
    expect(api.createSession).not.toHaveBeenCalled();
    await waitForReopen(false);
  });

  it("restores a pinned SSH tab from its sidebar row without resuming a manually disconnected host", async () => {
    const { saved } = sshTabsWithTask();
    const [task, remote, background] = saved.document.tabs;
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: true });
    render(<TerminalPage />);
    await screen.findByRole("status", { name: "Host connection for test: Disconnected manually" });
    chooseSessionAction("remembered", "Close tab");
    await waitForReopen(true);

    fireEvent.click(screen.getByRole("button", { name: "~/work — remembered" }));
    const reopened = await screen.findByRole("tab", { name: "remembered on test", selected: true });
    await waitFor(() => expect(document.activeElement).toBe(reopened));
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: [remote, task, background], pinned_tabs: [remote], active_tab: remote,
    }));
    expectNoSshActivation();
    await waitForReopen(false);
  });

  it.each(["button", "menu", "middle click"])("restores a closed task to its original pinned slot on undo (%s)", async (trigger) => {
    const { saved } = newTabWorkspace();
    const [first, source, task, last] = saved.document.tabs;
    api.loadWorkspace.mockResolvedValue({ ...saved, document: {
      ...saved.document, tabs: [task, first, source, last], pinned_tabs: [task, first],
    } });
    render(<TerminalPage />);
    const active = await screen.findByRole("tab", { name: "source on local", selected: true });
    const connection_count = attachment.connect.mock.calls.length;
    if (trigger === "menu") closeFromTabMenu("Saved task on Local");
    else if (trigger === "middle click") middleClickBackgroundTab(screen.getByRole("tab", { name: "Saved task on Local", selected: false }));
    else fireEvent.click(screen.getByRole("button", { name: "Close Saved task tab" }));
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: [first, source, last], pinned_tabs: [first], active_tab: source,
    }));
    await waitFor(() => expect(api.syncCommandMenu).toHaveBeenLastCalledWith(expect.arrayContaining([
      expect.objectContaining({ command_id: COMMAND_IDS.reopenClosedTab, enabled: true }),
    ]), expect.objectContaining({ commands: "Commands" })));
    expect(screen.getByRole("tab", { selected: true })).toBe(active);
    if (trigger === "middle click") expect(document.activeElement).toBe(active);
    expect(attachment.detach).not.toHaveBeenCalled();
    expect(attachment.connect).toHaveBeenCalledTimes(connection_count);
    nativeCommand(COMMAND_IDS.reopenClosedTab);
    const restored = await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    expect(screen.getAllByRole("tab")[0]).toBe(restored);
    expect(restored.parentElement?.getAttribute("data-pinned")).toBe("true");
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: [task, first, source, last], pinned_tabs: [task, first], active_tab: task,
    }));
    expect(attachment.connect).toHaveBeenCalledTimes(connection_count);
  });

  function waitForReopen(enabled: boolean) {
    return waitFor(() => expect(api.syncCommandMenu).toHaveBeenLastCalledWith(
      expect.arrayContaining([expect.objectContaining({ command_id: COMMAND_IDS.reopenClosedTab, enabled })]),
      expect.objectContaining({ commands: "Commands" }),
    ));
  }

  it("closes other tabs around a background shell, keeping pins and undoing in reverse strip order", async () => {
    const { saved, source } = newTabWorkspace();
    const [first, , , last] = saved.document.tabs;
    const remote = snapshot().document.sessions[0];
    saved.document.sessions.push(remote);
    saved.document.tabs.push({ kind: "session", host_id: remote.host_id, session_id: remote.session_id });
    saved.document.pinned_tabs = [first];
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: true });
    const anchor_key = sessionKey({ ...source, session_id: "last" });
    attachment.session_keys.add(anchor_key);
    render(<TerminalPage />);
    const anchor = await screen.findByRole("tab", { name: "last on local", selected: false });
    attachment.connect.mockClear();
    fireEvent.contextMenu(anchor);
    fireEvent.click(screen.getByRole("menuitem", { name: "Close other tabs" }));

    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: [first, last], pinned_tabs: [first], active_tab: last,
    }));
    expect(screen.getByRole("tab", { selected: true })).toBe(anchor);
    expect(attachment.closeSession.mock.calls.map(([session]) => session.session_id)).toEqual([remote.session_id, "source"]);
    expect(api.sessionCache.mock.calls.map(([action]) => action.session_id)).toEqual([remote.session_id, "source"]);
    expect(api.sessionCache.mock.calls[0][0].target).toBeUndefined();
    expect(attachment.selectExisting).toHaveBeenCalledExactlyOnceWith(anchor_key);
    expect(attachment.detach).not.toHaveBeenCalled();
    expect(api.killSession).not.toHaveBeenCalled();
    expect(api.taskRequest.mock.calls.every(([request]) => request.type === "list_tasks")).toBe(true);

    await waitForReopen(true);
    fireEvent.click(screen.getByRole("button", { name: "More tab options" }));
    const menu = within(screen.getByRole("menu", { name: "More tab options" }));
    const newest = menu.getByRole("menuitem", { name: /remembered.*test/i });
    expect(menu.getAllByRole("menuitem").slice(-3)).toEqual([
      newest, menu.getByRole("menuitem", { name: /Saved task.*Local/i }), menu.getByRole("menuitem", { name: /source.*local/i }),
    ]);
    fireEvent.click(newest);
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    expectNoSshActivation();
    nativeCommand(COMMAND_IDS.reopenClosedTab);
    await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    nativeCommand(COMMAND_IDS.reopenClosedTab);
    await screen.findByRole("tab", { name: "source on local", selected: true });
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1].tabs).toEqual(saved.document.tabs));
    expect(attachment.connect).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ session_id: "source" }), { exact_session_id: true });
  });

  it("closes only tabs to the right and ignores a second close while their archive is pending", async () => {
    const { saved } = newTabWorkspace();
    const [first, source] = saved.document.tabs;
    let finish!: () => void;
    api.sessionCache.mockImplementationOnce(() => new Promise<void>((resolve) => { finish = resolve; }));
    render(<TerminalPage />);
    const active = await screen.findByRole("tab", { name: "source on local", selected: true });
    const connections = attachment.connect.mock.calls.length;
    fireEvent.keyDown(active, { key: "F10", shiftKey: true });
    fireEvent.click(screen.getByRole("menuitem", { name: "Close tabs to the right" }));
    await waitFor(() => expect(finish).toBeTypeOf("function"));
    expect(screen.getByText("Closing 2 tabs…").getAttribute("role")).toBe("status");
    const duplicate = screen.getByRole("button", { name: "Close last tab" });
    expect(duplicate.hasAttribute("disabled")).toBe(true);
    fireEvent.click(duplicate);
    fireEvent.contextMenu(active);
    expect(screen.queryByRole("menuitem", { name: "Close tabs to the right" })).toBeNull();
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    await act(async () => finish());
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: [first, source], active_tab: source,
    }));
    expect(screen.getByRole("tab", { selected: true })).toBe(active);
    expect(screen.queryByText("Closing 2 tabs…")).toBeNull();
    expect(attachment.closeSession).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ session_id: "last" }));
    expect(api.sessionCache).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ kind: "archive", session_id: "last" }));
    expect(attachment.selectExisting).not.toHaveBeenCalled();
    expect(attachment.connect).toHaveBeenCalledTimes(connections);
    expect(attachment.detach).not.toHaveBeenCalled();
  });

  it("protects a pending group archive from a native window close and saves the reduced strip on retry", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    const { saved } = newTabWorkspace();
    const [first, source] = saved.document.tabs;
    let finish!: () => void;
    api.sessionCache.mockImplementationOnce(() => new Promise<void>((resolve) => { finish = resolve; }));
    render(<TerminalPage />);
    const active = await screen.findByRole("tab", { name: "source on local", selected: true });
    fireEvent.contextMenu(active);
    fireEvent.click(screen.getByRole("menuitem", { name: "Close tabs to the right" }));
    await waitFor(() => expect(finish).toBeTypeOf("function"));
    const closeWindow = () => nativeWindow.onCloseRequested.mock.calls[0][0]({ preventDefault: vi.fn() });
    await act(closeWindow);
    const warning = "Wait for ongoing operations before closing the window.";
    expect(screen.getByText(warning)).toBeTruthy();
    expect(api.closeAttachmentWindow).not.toHaveBeenCalled();
    await act(async () => finish());
    await waitFor(() => expect(screen.queryByText(warning)).toBeNull());
    await act(closeWindow);
    expect(api.closeAttachmentWindow).toHaveBeenCalledOnce();
    expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({ tabs: [first, source], active_tab: source });
  });

  it("keeps a shell whose archive failed and retries it without closing successful tabs twice", async () => {
    const { saved } = newTabWorkspace();
    const [first, source] = saved.document.tabs;
    api.sessionCache.mockRejectedValueOnce(new Error("Local disk is full"));
    render(<TerminalPage />);
    const active = await screen.findByRole("tab", { name: "source on local", selected: true });
    const closeOthers = () => {
      fireEvent.contextMenu(active);
      fireEvent.click(screen.getByRole("menuitem", { name: "Close other tabs" }));
    };
    closeOthers();
    await screen.findByText("Could not close first");
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: [first, source], active_tab: source,
    }));
    expect(screen.getByRole("tab", { name: "first on local" })).toBeTruthy();
    closeOthers();
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: [source], active_tab: source,
    }));
    expect(api.sessionCache.mock.calls.map(([action]) => action.session_id)).toEqual(["first", "last", "first"]);
    expect(api.killSession).not.toHaveBeenCalled();
  });

  it("names the last closed shell in the tab options and reopens it without creating a session", async () => {
    newTabWorkspace();
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "source on local", selected: true });
    fireEvent.click(screen.getByRole("button", { name: "Close source tab" }));
    await waitForReopen(true);
    fireEvent.click(screen.getByRole("button", { name: "More tab options" }));
    const reopen = screen.getByRole("menuitem", { name: "Reopen Closed Tab" });
    expect(reopen.textContent).toContain("source");
    expect(reopen.getAttribute("aria-description")).toMatch(/source · local/i);
    fireEvent.click(reopen);
    await screen.findByRole("tab", { name: "source on local", selected: true });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(api.createSession).not.toHaveBeenCalled();
  });

  it("chooses an older remote by host in tab options while keeping the current shell open", async () => {
    const { saved } = newTabWorkspace();
    const [, source, task] = saved.document.tabs;
    const remembered = snapshot().document.sessions[0];
    const remote = { kind: "session", host_id: remembered.host_id, session_id: remembered.session_id } as const;
    const other = { ...remote, host_id: "unused-id" };
    saved.document.sessions.push(remembered, { ...remembered, host_id: other.host_id });
    saved.document.tabs = [task, source, remote, other];
    saved.document.pinned_tabs = [task];
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: false });
    render(<TerminalPage />);
    const active = await screen.findByRole("tab", { name: "source on local", selected: true });
    for (const name of ["remembered on test", "remembered on unused", "Saved task on Local"]) {
      closeFromTabMenu(name);
      await waitFor(() => expect(screen.queryByRole("tab", { name })).toBeNull());
    }
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: [source], active_tab: source,
    }));

    const saves = api.updateWorkspace.mock.calls.length;
    const options = screen.getByRole("button", { name: "More tab options" });
    fireEvent.click(options);
    const menu = within(screen.getByRole("menu", { name: "More tab options" }));
    const oldest = menu.getByRole("menuitem", { name: /remembered.*test/i });
    expect(menu.getAllByRole("menuitem").slice(-3)).toEqual([
      menu.getByRole("menuitem", { name: /Saved task.*Local/i }),
      menu.getByRole("menuitem", { name: /remembered.*unused/i }),
      oldest,
    ]);
    fireEvent.keyDown(menu.getAllByRole("menuitem")[0], { key: "End" });
    expect(document.activeElement).toBe(oldest);
    fireEvent.keyDown(oldest, { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(options);
    expect(screen.getByRole("tab", { selected: true })).toBe(active);
    expect(api.updateWorkspace).toHaveBeenCalledTimes(saves);
    expect(attachment.detach).not.toHaveBeenCalled();
    expectNoSshActivation();

    fireEvent.click(options);
    fireEvent.click(screen.getByRole("menuitem", { name: /remembered.*test/i }));
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    expect(screen.queryByRole("menu")).toBeNull();
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: [source, remote], active_tab: remote,
    }));
    nativeCommand(COMMAND_IDS.reopenClosedTab);
    await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: [task, source, remote], active_tab: task, pinned_tabs: [task],
    }));
    expect(screen.getByRole("tab", { name: "source on local", selected: false })).toBeTruthy();
    expect(api.createSession).not.toHaveBeenCalled();
    expect(api.killSession).not.toHaveBeenCalled();
    expectNoSshActivation();
  });

  it("restores adjacent shell and task positions when picking the earlier close first", async () => {
    const { saved } = newTabWorkspace();
    const original = saved.document.tabs;
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "source on local", selected: true });
    fireEvent.click(screen.getByRole("button", { name: "Close source tab" }));
    await waitForReopen(true);
    fireEvent.click(screen.getByRole("button", { name: "Close Saved task tab" }));
    expect(screen.getAllByRole("tab")).toHaveLength(2);
    fireEvent.click(screen.getByRole("button", { name: "More tab options" }));
    fireEvent.click(screen.getByRole("menuitem", { name: /source.*local/i }));
    await screen.findByRole("tab", { name: "source on local", selected: true });
    nativeCommand(COMMAND_IDS.reopenClosedTab);
    await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    expect(screen.getAllByRole("tab").map((tab) => tab.getAttribute("aria-label"))).toEqual([
      "first on local", "source on local", "Saved task on Local", "last on local",
    ]);
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: original, active_tab: original[2],
    }));
    expect(api.createSession).not.toHaveBeenCalled();
    expect(api.killSession).not.toHaveBeenCalled();
  });

  it("reopens closed task and shell tabs in reverse order with their original identities", async () => {
    const { source, saved } = newTabWorkspace();
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "source on local", selected: true });
    await waitForReopen(false);

    fireEvent.click(screen.getByRole("button", { name: "Close source tab" }));
    await waitForReopen(true);
    expect(screen.queryByRole("tab", { name: "source on local" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Close Saved task tab" }));
    expect(screen.queryByRole("tab", { name: "Saved task on Local" })).toBeNull();

    attachment.connect.mockClear();
    nativeCommand(COMMAND_IDS.reopenClosedTab);
    await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    expect(screen.queryByRole("tab", { name: "source on local" })).toBeNull();
    expect(attachment.connect).not.toHaveBeenCalled();

    nativeCommand(COMMAND_IDS.reopenClosedTab);
    await screen.findByRole("tab", { name: "source on local", selected: true });
    expect(screen.getAllByRole("tab").map((tab) => tab.getAttribute("aria-label"))).toEqual([
      "first on local", "source on local", "Saved task on Local", "last on local",
    ]);
    expect(attachment.connect).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ session_id: source.session_id }), { exact_session_id: true });
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall![1].tabs).toEqual(saved.document.tabs));
    await waitForReopen(false);
    expect(api.createSession).not.toHaveBeenCalled();
    expect(api.killSession).not.toHaveBeenCalled();
    expect(api.taskRequest.mock.calls.every(([request]) => request.type === "list_tasks")).toBe(true);
  });

  it.each(["disconnected", "retry_wait", "error"] as const)("archives a %s SSH tab from the local cache only", async (phase) => {
    const session = restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0];
    attachment.states = [{ ...attachment.state, phase, session } as AttachmentViewState];
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: true });
    render(<TerminalPage />);
    fireEvent.click(await screen.findByRole("button", { name: "Close remembered tab" }));
    await waitForReopen(true);
    expect(api.sessionCache).toHaveBeenCalledWith(expect.objectContaining({
      kind: "archive", host_key: "host:test-id", session_id: session.session_id, target: undefined,
    }));
    nativeCommand(COMMAND_IDS.reopenClosedTab);
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    expectNoSshActivation();
  });

  it.each(["default", "backup"])("only reattaches a closed live tab via its original method when %s is connected", async (method) => {
    savedHostWithTwoMethods(method);
    const session = restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0];
    attachment.states = [{ ...attachment.state, phase: "attached", session } as AttachmentViewState];
    render(<TerminalPage />);
    await screen.findByRole("status", { name: "Host connection for test: SSH connected" });
    fireEvent.click(screen.getByRole("button", { name: "Close remembered tab" }));
    await waitForReopen(true);
    expect(api.sessionCache).toHaveBeenCalledWith(expect.objectContaining({
      kind: "archive", session_id: "known-id", target: session.target,
    }));
    attachment.states = [];
    nativeCommand(COMMAND_IDS.reopenClosedTab);
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    if (method === "default") {
      await waitFor(() => expect(attachment.connect).toHaveBeenCalledExactlyOnceWith(
        expect.objectContaining({ session_id: "known-id" }), { exact_session_id: true },
      ));
    } else {
      expectNoSshActivation();
    }
  });

  it("restores an older SSH tab by host and leaves the newest pinned task for the reopen shortcut", async () => {
    const saved = snapshot();
    const task = { kind: "task", host_id: "local", task_id: "job" } as const;
    const remote = { kind: "session", host_id: "test-id", session_id: "known-id" } as const;
    const other = { ...remote, host_id: "unused-id" };
    saved.document.sessions.push({ ...saved.document.sessions[0], host_id: other.host_id });
    saved.document.task_references = [{ host_id: task.host_id, task_id: task.task_id, definition_id: null, applied_revision: null, is_default: false }];
    saved.document.tabs = [task, remote, other];
    saved.document.pinned_tabs = [task];
    saved.document.active_tab = task;
    api.loadWorkspace.mockResolvedValue(saved);
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: false });
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    for (const name of ["remembered on test", "remembered on unused"]) {
      closeFromTabMenu(name);
      await waitFor(() => expect(screen.queryByRole("tab", { name })).toBeNull());
    }
    fireEvent.click(screen.getByRole("button", { name: "Close Saved task tab" }));
    const start = await screen.findByRole("region", { name: "Open a terminal" });
    const recent = within(await within(start).findByRole("list", { name: "Recently closed" }));
    const oldest = recent.getByRole("button", { name: /Reopen.*remembered.*test/i });
    expect(recent.getAllByRole("button")).toEqual([
      recent.getByRole("button", { name: /Reopen.*Saved task.*Local/i }),
      recent.getByRole("button", { name: /Reopen.*remembered.*unused/i }),
      oldest,
    ]);
    expectNoSshActivation();
    fireEvent.click(oldest);
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: [remote], active_tab: remote,
    }));
    nativeCommand(COMMAND_IDS.reopenClosedTab);
    await screen.findByRole("tab", { name: "Saved task on Local", selected: true });
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: [task, remote], pinned_tabs: [task], active_tab: task,
    }));
    expect(api.taskRequest.mock.calls.every(([request]) => request.type === "list_tasks")).toBe(true);
    expect(api.killSession).not.toHaveBeenCalled();
    expectNoSshActivation();
  });

  it("offers the last closed remote tab by name and host without opening an SSH connection", async () => {
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: false });
    render(<TerminalPage />);
    const remote = await screen.findByRole("tab", { name: "remembered on test", selected: true });
    fireEvent.click(screen.getByRole("button", { name: "Close remembered tab" }));
    await waitFor(() => expect(remote.isConnected).toBe(false));
    await waitForReopen(true);
    const start = await screen.findByRole("region", { name: "Open a terminal" });
    const reopen = within(start).getByRole("button", { name: /reopen/i });
    expect(reopen.matches(".workspace-reopen")).toBe(true);
    expect(reopen.textContent).toContain("remembered");
    expect(reopen.textContent).toContain("test");

    fireEvent.click(reopen);
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    expect(screen.getByRole("button", { name: "Connect host" })).toBeTruthy();
    expect(screen.queryByRole("region", { name: "Open a terminal" })).toBeNull();
    await waitForReopen(false);
    expectNoSshActivation();
  });

  it("loads local archives on demand and restores focus to the empty workspace after Close", async ({ onTestFinished }) => {
    if (typeof HTMLDialogElement.prototype.showModal !== "function") {
      HTMLDialogElement.prototype.showModal = function () { this.open = true; };
      onTestFinished(() => { Reflect.deleteProperty(HTMLDialogElement.prototype, "showModal"); });
    }
    const saved = snapshot();
    saved.document.tabs = [];
    saved.document.active_tab = null;
    api.loadWorkspace.mockResolvedValue(saved);
    api.sshConnectionStatus.mockResolvedValue({ connected: false, manually_disconnected: false });
    api.sessionArchive.mockResolvedValue({ kind: "list", archives: [] });
    const user = userEvent.setup();
    render(<TerminalPage />);
    const start = await screen.findByRole("region", { name: "Open a terminal" });
    expect(start.querySelector(".workspace-reopen")).toBeNull();
    const archives = within(start).getByRole("button", { name: "Archived sessions" });
    expect(archives.matches(".workspace-archives")).toBe(true);
    expect(api.sessionArchive).not.toHaveBeenCalled();
    await user.click(archives);
    const dialog = await screen.findByRole("dialog", { name: "Archived sessions" });
    expect(api.sessionArchive).toHaveBeenCalledExactlyOnceWith({ kind: "list" });
    await user.click(within(dialog).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(document.activeElement).toBe(archives));
    shortcut("KeyP");
    fireEvent.change(screen.getByRole("combobox", { name: "Search commands" }), { target: { value: "scrollback" } });
    fireEvent.click(screen.getByRole("option", { name: /Archived sessions/ }));
    const from_palette = await screen.findByRole("dialog", { name: "Archived sessions" });
    expect(api.sessionArchive).toHaveBeenCalledTimes(2);
    await user.click(within(from_palette).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(document.activeElement).toBe(archives));
    expectNoSshActivation();
  });

  it("lets the user reach a single tab with unseen output behind About", async () => {
    const session = restoreWorkspace(snapshot().document, hostSnapshot().document).sessions[0];
    const key = sessionKey(session);
    Object.assign(attachment.state, { phase: "attached", session });
    attachment.session_keys.add(key);
    render(<TerminalPage />);
    await screen.findByRole("tab", { name: "remembered on test", selected: true });
    const button = screen.getByRole<HTMLButtonElement>("button", { name: "Switch tab" });
    expect(button.disabled).toBe(true);
    nativeCommand(COMMAND_IDS.about);
    await screen.findByRole("heading", { name: "About ctmux" });
    act(() => attachment.on_live_output!(key));
    const row = screen.getByRole("button", { name: / — remembered$/ });
    expect(row.getAttribute("aria-description")).toContain("Unseen output");
    expect(row.closest(".session-row")?.getAttribute("data-unseen-output")).toBe("true");
    expect(button.getAttribute("aria-description")).toBe("1 tab with unseen output");
    expect(button.disabled).toBe(false);
    fireEvent.click(button);
    fireEvent.click(await screen.findByRole("option", { name: /remembered .*Unseen output/ }));
    expect(screen.queryByRole("heading", { name: "About ctmux" })).toBeNull();
    expect(row.getAttribute("aria-description")).not.toContain("Unseen output");
    expect(row.closest(".session-row")?.hasAttribute("data-unseen-output")).toBe(false);
    expect(button.disabled).toBe(true);
    expect(button.hasAttribute("aria-description")).toBe(false);
    expect(attachment.selectExisting).toHaveBeenCalledWith(key);
    expectNoSshActivation();
  });

  it.each(["menu", "middle click", "shortcut"])("closes a background task tab from the sidebar and reopens its running terminal (%s)", async (method) => {
    const { task_session, saved } = interactiveTaskWorkspace();
    const [first, source, task, last] = saved.document.tabs;
    saved.document.pinned_tabs = [first, task];
    render(<TerminalPage />);
    const name = "Task actions for Build";
    const trigger = await screen.findByRole("button", { name });
    const active = screen.getByRole("tab", { name: "source on local", selected: true });
    const build = screen.getByRole("tab", { name: "Build on Local" });
    const row = screen.getByRole("button", { name: "Build — interactive task" });
    if (method === "menu") {
      fireEvent.click(trigger);
      const open = within(screen.getByRole("menu", { name }));
      expect(open.getByRole("menuitem", { name: "Stop task" })).toBeTruthy();
      fireEvent.click(open.getByRole("menuitem", { name: "Close tab" }));
    } else if (method === "shortcut") {
      fireEvent.contextMenu(row);
      const item = screen.getByRole("menuitem", { name: "Close tab" });
      expect(item.getAttribute("aria-keyshortcuts")).toContain("W");
      nativeCommand(COMMAND_IDS.disconnect);
    } else {
      middleClickBackgroundTab(row);
    }
    await waitFor(() => expect(build.isConnected).toBe(false));
    if (method === "shortcut") {
      expect(screen.queryByRole("menu")).toBeNull();
      expect(document.activeElement).toBe(row);
      // The task is still listed, but another press must leave the shell alone.
      nativeCommand(COMMAND_IDS.disconnect);
    }
    expect(screen.getByRole("tab", { selected: true })).toBe(active);
    expect(attachment.detach).not.toHaveBeenCalled();
    expect(attachment.selectExisting).not.toHaveBeenCalled();
    expectNoSshActivation();

    api.inspectKnownSessions.mockResolvedValueOnce([
      { session_id: task_session.session_id, session: task_session, shell_state: null, error: null },
    ]);
    if (method === "menu") {
      fireEvent.click(screen.getByRole("button", { name }));
      const closed = within(screen.getByRole("menu", { name }));
      expect(closed.getByRole("menuitem", { name: "Stop task" })).toBeTruthy();
      fireEvent.click(closed.getByRole("menuitem", { name: "Open tab" }));
    } else {
      fireEvent.click(screen.getByRole("button", { name: "Build — interactive task" }));
    }
    await screen.findByRole("tab", { name: "Build on Local", selected: true });
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: [first, task, source, last], pinned_tabs: [first, task], active_tab: task,
    }));
    await waitFor(() => expect(attachment.connect).toHaveBeenCalledExactlyOnceWith(
      task_session, expect.objectContaining({ resize_with_window: true }),
    ));
    expect(api.taskRequest.mock.calls.every(([request]) => request.type === "list_tasks")).toBe(true);
    expect(api.killSession).not.toHaveBeenCalled();
    expect(api.createSession).not.toHaveBeenCalled();
  });

  it("stops only the chosen background task from the sidebar and keeps its tab", async () => {
    const { task } = interactiveTaskWorkspace();
    render(<TerminalPage />);
    const name = "Task actions for Build";
    const trigger = await screen.findByRole("button", { name });
    const active = screen.getByRole("tab", { name: "source on local", selected: true });
    const build = screen.getByRole("tab", { name: "Build on Local" });
    const stopped = { ...task, desired_state: "stopped", active_run: null };
    api.taskRequest.mockImplementation(async (request) => request.type === "stop_task"
      ? { type: "task_status", task: stopped }
      : { type: "task_list", tasks: [stopped] });
    fireEvent.click(trigger);
    const menu = within(screen.getByRole("menu", { name }));
    fireEvent.click(menu.getByRole("menuitem", { name: "Stop task" }));
    await waitFor(() => expect(trigger.isConnected).toBe(false));
    expect(api.taskRequest.mock.calls.filter(([request]) => request.type !== "list_tasks")).toEqual([
      [{ type: "stop_task", task: task.task_id }],
    ]);
    expect(screen.getByRole("tab", { selected: true })).toBe(active);
    expect(screen.getByRole("tab", { name: "Build on Local" })).toBe(build);
    expect(api.killSession).not.toHaveBeenCalled();
    expect(attachment.detach).not.toHaveBeenCalled();
    expectNoSshActivation();
  });

  it("marks background shell and interactive task output until each tab is viewed or closed", async () => {
    const { source, task_session } = interactiveTaskWorkspace();
    render(<TerminalPage />);
    const build = await screen.findByRole("tab", { name: "Build on Local" });
    const first = screen.getByRole("tab", { name: "first on local" });
    const selected = screen.getByRole("tab", { name: "source on local", selected: true });
    const first_row = screen.getByRole("button", { name: / — first$/ });
    const build_row = screen.getByRole("button", { name: "Build — interactive task" });
    const key = (session_id: string) => sessionKey({ target: { kind: "local" }, session_id });
    const marked = (item: HTMLElement) => item.closest("[data-unseen-output]") !== null;
    const emit = (session_key: string) => act(() => attachment.on_live_output!(session_key));
    const button = screen.getByRole("button", { name: "Switch tab" });

    const previous_writes = api.updateWorkspace.mock.calls.length;
    emit(sessionKey(source));
    emit(key("first"));
    emit(key("first"));
    emit(sessionKey(task_session));
    expect(button.getAttribute("aria-description")).toBe("2 tabs with unseen output");
    expect(marked(selected)).toBe(false);
    expect(marked(first)).toBe(true);
    expect(marked(build)).toBe(true);
    expect(marked(first_row)).toBe(true);
    expect(marked(build_row)).toBe(true);
    expect(api.updateWorkspace).toHaveBeenCalledTimes(previous_writes);

    fireEvent.click(build);
    expect(build.getAttribute("aria-selected")).toBe("true");
    expect(marked(build)).toBe(false);
    expect(marked(first)).toBe(true);
    expect(marked(build_row)).toBe(false);
    expect(marked(first_row)).toBe(true);
    emit(sessionKey(task_session));
    expect(marked(build)).toBe(false);
    expect(button.getAttribute("aria-description")).toBe("1 tab with unseen output");

    fireEvent.click(screen.getByRole("button", { name: "Close first tab" }));
    await waitFor(() => expect(first.isConnected).toBe(false));
    expect(build.getAttribute("aria-selected")).toBe("true");
    emit(key("first"));
    expect(button.hasAttribute("aria-description")).toBe(false);
    expect(marked(first_row)).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: / — first$/ }));
    expect(marked(await screen.findByRole("tab", { name: "first on local", selected: true }))).toBe(false);
  });

  it("keeps unseen output when canceling the tab switcher and clears only the chosen filtered tab", async () => {
    const { task_session } = interactiveTaskWorkspace();
    render(<TerminalPage />);
    const build = await screen.findByRole("tab", { name: "Build on Local" });
    const first = screen.getByRole("tab", { name: "first on local" });
    act(() => {
      attachment.on_live_output!(sessionKey({ target: { kind: "local" }, session_id: "first" }));
      attachment.on_live_output!(sessionKey(task_session));
    });
    const openSwitcher = async () => {
      nativeCommand(COMMAND_IDS.switchTab);
      return within(await screen.findByRole("dialog", { name: "Switch tab" }));
    };

    const switcher = await openSwitcher();
    expect(switcher.getByRole("option", { name: /^first .*Unseen output$/ })).toBeTruthy();
    expect(switcher.getByRole("option", { name: /^Build .*Unseen output$/ })).toBeTruthy();
    fireEvent.click(switcher.getByRole("button", { name: "Unseen output 2" }));
    expect(switcher.getAllByRole("option")).toHaveLength(2);
    expect(switcher.getAllByRole("option", { name: /Unseen output$/ })).toHaveLength(2);
    fireEvent.keyDown(switcher.getByRole("combobox", { name: "Find a tab" }), { key: "Escape", code: "Escape" });
    expect(screen.queryByRole("dialog", { name: "Switch tab" })).toBeNull();
    expect(screen.getByRole("tab", { name: "source on local", selected: true })).toBeTruthy();
    expect(first.getAttribute("aria-description")).toContain("Unseen output");
    expect(build.getAttribute("aria-description")).toContain("Unseen output");

    const reopened = await openSwitcher();
    fireEvent.click(reopened.getByRole("button", { name: "Unseen output 2" }));
    fireEvent.click(reopened.getByRole("option", { name: /^first .*Unseen output$/ }));
    expect(screen.getByRole("tab", { selected: true })).toBe(first);
    expect(first.getAttribute("aria-description")).not.toContain("Unseen output");
    expect(build.getAttribute("aria-description")).toContain("Unseen output");
    const remaining = await openSwitcher();
    expect(remaining.getByRole("button", { name: "Unseen output 1" })).toBeTruthy();
    expect(remaining.getByRole("option", { name: /Unseen output$/ }).textContent).toContain("Build");
  });

  it.each(["switch", "return", "close", "switch during save"] as const)("opens a pending new tab in the background after navigation (%s)", async (action) => {
    const { saved } = newTabWorkspace();
    const [first, source, task, last] = saved.document.tabs;
    const created = newSession();
    const created_tab = { kind: "session", host_id: "local", session_id: created.session_id };
    let finish!: () => void;
    const pending = new Promise<void>((resolve) => { finish = resolve; });
    if (action === "switch during save") {
      saved.document.pinned_tabs = [source, task];
      api.createSession.mockResolvedValueOnce(created);
      api.updateWorkspace.mockImplementation(async (_revision: string | null, document: WorkspaceDocument) => {
        if (document.sessions.some((session) => session.session_id === created.session_id)) await pending;
        return { revision: crypto.randomUUID(), document };
      });
    } else {
      api.createSession.mockImplementationOnce(async () => { await pending; return created; });
    }
    render(<TerminalPage />);
    await waitFor(() => expect(api.syncCommandMenu).toHaveBeenLastCalledWith(expect.arrayContaining([
      expect.objectContaining({ command_id: COMMAND_IDS.newTab, enabled: true }),
    ]), expect.objectContaining({ commands: "Commands" })));
    nativeCommand(COMMAND_IDS.newTab);
    await waitFor(() => expect(api.createSession).toHaveBeenCalledOnce());
    if (action === "switch during save") {
      await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1].sessions).toContainEqual(
        expect.objectContaining({ session_id: created.session_id }),
      ));
    }
    if (action === "close") {
      fireEvent.click(screen.getByRole("button", { name: "Close source tab" }));
    } else {
      fireEvent.click(screen.getByRole("tab", { name: "first on local" }));
      if (action === "return") fireEvent.click(screen.getByRole("tab", { name: "source on local" }));
    }
    const selected = await screen.findByRole("tab", {
      name: action === "close" ? "Saved task on Local" : action === "return" ? "source on local" : "first on local",
      selected: true,
    });
    selected.focus();
    attachment.connect.mockClear();
    attachment.selectExisting.mockClear();

    await act(async () => finish());
    const expected_tabs = {
      switch: [first, source, created_tab, task, last],
      return: [first, source, created_tab, task, last],
      close: [first, task, last, created_tab],
      "switch during save": [source, task, created_tab, first, last],
    }[action];
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: expected_tabs, active_tab: action === "close" ? task : action === "return" ? source : first,
    }));
    const workspace: WorkspaceDocument = api.updateWorkspace.mock.lastCall![1];
    expect(workspace.sessions.filter((session) => session.session_id === created.session_id)).toHaveLength(1);
    expect(localSidebarNames()).toEqual(["first", "source", "created-shell", "last"]);
    if (action === "switch during save") expect(workspace.pinned_tabs).toEqual([source, task]);
    expect(screen.getByRole("tab", { selected: true })).toBe(selected);
    expect(document.activeElement).toBe(selected);
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(attachment.selectExisting).not.toHaveBeenCalled();

    const background = screen.getByRole("tab", { name: "created-shell on local", selected: false });
    expect(background.getAttribute("aria-description")).toContain("~/source");
    fireEvent.click(background);
    await screen.findByRole("tab", { name: "created-shell on local", selected: true });
    expect(attachment.connect).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ session_id: created.session_id }), expect.objectContaining({ exact_session_id: true }),
    );
    expect(api.createSession).toHaveBeenCalledOnce();
  });

  it("keeps the neighboring task when closing the source and saving the new shell finish together", async () => {
    const { saved } = newTabWorkspace();
    const [first, , task, last] = saved.document.tabs;
    const created = newSession();
    let finishArchive!: () => void;
    let finishSave!: () => void;
    api.sessionCache.mockImplementationOnce(() => new Promise<void>((resolve) => { finishArchive = resolve; }));
    api.createSession.mockResolvedValueOnce(created);
    api.updateWorkspace.mockImplementation(async (_revision: string | null, document: WorkspaceDocument) => {
      if (!finishSave && document.sessions.some((session) => session.session_id === created.session_id)) {
        await new Promise<void>((resolve) => { finishSave = resolve; });
      }
      return { revision: crypto.randomUUID(), document };
    });
    render(<TerminalPage />);
    fireEvent.click(await screen.findByRole("button", { name: "New tab in current folder" }));
    await waitFor(() => expect(finishSave).toBeTypeOf("function"));
    fireEvent.click(screen.getByRole("button", { name: "Close source tab" }));
    await waitFor(() => expect(finishArchive).toBeTypeOf("function"));
    attachment.connect.mockClear();
    await act(async () => {
      finishArchive();
      finishSave();
    });
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1]).toMatchObject({
      tabs: [first, task, last, { kind: "session", host_id: "local", session_id: created.session_id }],
      active_tab: task,
    }));
    expect(attachment.connect).not.toHaveBeenCalled();
  });

  it("does not attach, kill, or duplicate a shell when saving after creation fails", async () => {
    api.createSession.mockResolvedValue({
      target: { kind: "local" },
      session_id: "unsaved",
      name: "created-once",
      status: "running",
      next_sequence: "0",
      terminal_size: {
        columns: 80,
        rows: 24,
        pixel_width: null,
        pixel_height: null,
      },
    });
    api.updateWorkspace.mockRejectedValue({
      code: "workspace_io_failed",
      message: "disk full",
    });
    render(<TerminalPage />);
    await screen.findByRole("button", { name: "Connect host" });
    fireEvent.click(sidebarAction("New shell"));
    fireEvent.click(screen.getByRole("option", { name: "Local" }));
    fireEvent.click(screen.getByRole("button", { name: "Create shell" }));
    await waitFor(() => expect(api.createSession).toHaveBeenCalledOnce());
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(api.killSession).not.toHaveBeenCalled();
    expect(attachment.connect).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Retry saving" })).toBeNull();
    expect(document.querySelector(".workspace-feedback")).toBeNull();
    const log = screen.getByRole("log", { name: "Notifications" });
    expect(within(log).queryByRole("article")).toBeNull();

    fireEvent.click(await screen.findByRole("button", { name: "Notifications, 1 unread" }));
    const center = screen.getByRole("region", { name: "Notification center" });
    const failure = within(center).getByRole("article", { name: "Workspace" });
    expect(within(failure).getByText("disk full")).toBeTruthy();
    api.updateWorkspace.mockImplementation(async (_revision: string | null, document: WorkspaceDocument) => ({
      revision: crypto.randomUUID(), document,
    }));
    fireEvent.click(within(failure).getByRole("button", { name: "Retry saving" }));
    await waitFor(() => expect(api.updateWorkspace.mock.lastCall?.[1].sessions).toEqual(expect.arrayContaining([
      expect.objectContaining({ session_id: "unsaved" }),
    ])));
    fireEvent.click(screen.getByRole("button", { name: "Notifications" }));
    const recovered = within(screen.getByRole("region", { name: "Notification center" })).getByRole("article", { name: "Workspace" });
    await waitFor(() => expect(within(recovered).getByText("Resolved")).toBeTruthy());
    expect(within(recovered).queryByRole("button", { name: "Retry saving" })).toBeNull();
    expect(api.createSession).toHaveBeenCalledOnce();
  });
});
