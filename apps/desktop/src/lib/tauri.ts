import { Channel, invoke as nativeInvoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { targetKey } from "../features/targets/targets";
import { LocalizedError } from "../features/i18n/messages";
import type {
  AboutRuntimeStatus,
  AboutRuntimeSyncResult,
  AttachmentAckRequest,
  AttachmentDeliveryRequest,
  AttachmentEvent,
  AttachmentDividerResizeRequest,
  AttachmentIdRequest,
  AttachmentInputRequest,
  AttachmentInputDecisionRequest,
  AttachmentLeaseRequest,
  AttachmentPaneResizeRequest,
  AttachmentResizeRequest,
  AttachmentViewZoomRequest,
  HistoryFindAction,
  HistoryFindResponse,
  CreateSessionRequest,
  ConnectionTarget,
  DownloadDestination,
  DownloadProgress,
  FilePreviewRequest,
  FileRequest,
  FileResponse,
  PreviewSnapshot,
  ComponentUpdateRequest,
  ComponentUpdateProgress,
  ComponentUpdateHostResult,
  ComponentUpdateCatalog,
  BundleChannel,
  SshConnectionTarget,
  VpnOwnerTarget,
  KillSessionRequest,
  OpenAttachmentRequest,
  OpenAttachmentResponse,
  OpenvpnCredentials,
  RenameSessionRequest,
  RestartLocalDaemonResponse,
  SaveSshConfigHostResponse,
  SessionListResponse,
  SessionSummary,
  SshConfigHostCatalog,
  TailscaleDeviceCatalog,
  SshHostDefinition,
  SshIdentityFileCatalog,
  SshPrompt,
  RemoteAgentInstallResult,
  RemoteCtmuxRestartResult,
  RemoteIdentity,
  RemoteAgentInstallProgress,
  WorkspaceDocument,
  WorkspaceSnapshot,
  SessionInspection,
  KeybindingsSnapshot,
  KeybindingsDocument,
  NativeCommandBinding,
  NativeCommandMenuResult,
  TaskDefinition,
  TaskDefinitionScope,
  TaskDefinitionCatalog,
  SavedTaskDefinition,
  LocalPortForward,
  PortForwardProtocol,
  PortForwardStatus,
  TcpListenerCatalog,
  LocalPortAvailability,
  HostCatalogDocument,
  HostCatalogSnapshot,
  SshConnectionStatus,
  SshReachability,
  VpnSaveInput,
  VpnEnrollmentInput,
  VpnEnrollmentSaveResult,
  VpnEnrollmentSnapshot,
  VpnConnectionsSnapshot,
  VpnActionResult,
  VpnSnapshot,
  ComponentVersionsSnapshot,
  DesktopBuildInfo,
  UpdaterBuildInfo,
  ComponentBundlesSnapshot,
  ComponentBundleSelection,
  ComponentBundleSelectionResult,
  ComponentBundlePhase,
  ComponentActionPreflight,
  ComponentActionResult,
  ComponentReconnectResult,
  CredentialTarget,
  CredentialsSnapshot,
  IdentitySnapshot,
  SaveIdentityPassphraseRequest,
} from "./types";

function invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  const target = (args?.request as { target?: ConnectionTarget } | undefined)?.target;
  const stopsForward = command === "configure_port_forward" &&
    (args?.request as { enabled?: boolean } | undefined)?.enabled === false;
  if (target?.kind === "ssh" && target.unavailable && !stopsForward) {
    return Promise.reject(new Error(target.unavailable));
  }
  return nativeInvoke<T>(command, args);
}

export function openExternalUrl(url: string): Promise<void> {
  return invoke("open_external_url", { url });
}

export function openLocalHtml({ target, path, cwd }: FilePreviewRequest): Promise<void> {
  return invoke("open_local_html", { target, path, cwd });
}

export function openSshHtml(
  target: SshConnectionTarget,
  { path, content, truncated }: Pick<PreviewSnapshot, "path" | "content" | "truncated">,
  signal?: AbortSignal,
): Promise<void> {
  return invokeFileCommand("open_ssh_html", {
    target, path, source: content, truncated, request_id: crypto.randomUUID(),
  }, signal);
}

export function downloadFile(
  { target, path, cwd, filename }: Pick<FilePreviewRequest, "target" | "path" | "cwd"> & { filename: string | null },
  signal?: AbortSignal,
  options?: { destination: DownloadDestination; on_progress: (progress: DownloadProgress) => void },
): Promise<string | null> {
  return invokeFileCommand("download_file", {
    target, path, cwd, filename, destination: options?.destination ?? "downloads", request_id: crypto.randomUUID(),
  }, signal, options?.on_progress);
}

let file_document: Promise<string> | null = null;

function fileDocument(): Promise<string> {
  if (!file_document) file_document = invoke<string>("file_document").catch((failure) => { file_document = null; throw failure; });
  return file_document;
}

export function fileRequest(request: FileRequest, signal?: AbortSignal): Promise<FileResponse> {
  return invokeFileCommand("file_request", request, signal);
}

async function invokeFileCommand<Request extends { request_id: string; target: ConnectionTarget }, Response>(
  command: "file_request" | "open_ssh_html" | "download_file",
  request: Request,
  signal?: AbortSignal,
  onProgress?: (progress: DownloadProgress) => void,
): Promise<Response> {
  signal?.throwIfAborted();
  if (request.target.kind === "ssh" && request.target.unavailable) throw new Error(request.target.unavailable);
  const document_id = await fileDocument();
  signal?.throwIfAborted();
  const on_progress = command === "download_file" ? new Channel<DownloadProgress>() : null;
  if (on_progress) on_progress.onmessage = (progress) => {
    if (!signal?.aborted) onProgress?.(progress);
  };
  const cancel = () => { void invoke("cancel_file_request", { request: { request_id: request.request_id, document_id } }).catch(() => {}); };
  signal?.addEventListener("abort", cancel, { once: true });
  try {
    const response = await invoke<Response>(command, {
      request: { ...request, document_id },
      ...(on_progress && { on_progress }),
    });
    signal?.throwIfAborted();
    return response;
  } finally {
    if (on_progress) on_progress.onmessage = () => {};
    signal?.removeEventListener("abort", cancel);
  }
}

export function openPreviewWindow(snapshot: PreviewSnapshot, window_title?: string): Promise<string> {
  return invoke("open_preview_window", { request: { snapshot, window_title } });
}

export function loadPreviewWindow(): Promise<PreviewSnapshot> {
  return invoke("load_preview_window");
}

export async function closePreviewWindow(): Promise<void> {
  await getCurrentWindow().destroy();
}

export function getDesktopBuild(): Promise<DesktopBuildInfo> {
  return invoke("get_desktop_build");
}

export function getUpdaterBuild(): Promise<UpdaterBuildInfo> {
  return invoke("get_updater_build");
}

export async function getComponentVersions(host_id?: string): Promise<ComponentVersionsSnapshot> {
  return invoke("get_component_versions", host_id ? { host_id } : undefined);
}

function runtimeTarget(target: ConnectionTarget) {
  if (target.kind === "local_wsl") throw new LocalizedError("about.runtime_saved_required");
  if (target.kind === "local") return { host_id: null, method_id: null };
  if (target.unavailable) throw new Error(target.unavailable);
  if (!target.host_id) throw new LocalizedError("about.runtime_saved_required");
  return { host_id: target.host_id, method_id: target.method_id ?? null };
}

export async function getAboutRuntimeStatus(target: ConnectionTarget): Promise<AboutRuntimeStatus> {
  return invoke("about_runtime_status", runtimeTarget(target));
}

export async function fetchAboutRuntimeTarget(target_triple: string, channel: BundleChannel, attempt_id: string): Promise<void> {
  return invoke("fetch_about_runtime_target", { target_triple, channel, attempt_id });
}

export async function syncAboutRuntime(target: ConnectionTarget, attempt_id: string): Promise<AboutRuntimeSyncResult> {
  return invoke("sync_about_runtime", { ...runtimeTarget(target), attempt_id });
}

export async function getComponentBundles(): Promise<ComponentBundlesSnapshot> {
  return invoke("get_component_bundles");
}

export async function checkComponentUpdates(channel?: BundleChannel, refresh = false): Promise<ComponentUpdateCatalog> {
  return invoke("check_component_updates", { request: { channel: channel ?? null, refresh } });
}

export function componentUpdateCheckoutAvailable(): Promise<boolean> {
  return invoke("component_update_checkout_available");
}

export async function selectComponentBundle(
  request: ComponentBundleSelection,
  on_progress: (phase: ComponentBundlePhase) => void,
): Promise<ComponentBundleSelectionResult> {
  const channel = new Channel<ComponentBundlePhase>();
  channel.onmessage = on_progress;
  return invoke("select_component_bundle", { request, on_progress: channel });
}

export async function listSavedCredentials(targets: CredentialTarget[]): Promise<CredentialsSnapshot> {
  return invoke("list_saved_credentials", { request: { targets } });
}

export async function importCredentialMetadata(): Promise<void> {
  await invoke("import_credential_metadata");
}

export async function forgetSavedCredential(credential_id: string): Promise<void> {
  await invoke("forget_saved_credential", { request: { credential_id } });
}

export async function listIdentityFiles(targets: CredentialTarget[]): Promise<IdentitySnapshot> {
  return invoke("list_credential_identity_files", { request: { targets } });
}

export async function saveIdentityPassphrase(request: SaveIdentityPassphraseRequest): Promise<void> {
  await invoke("save_identity_passphrase", { request });
}

export async function forgetIdentityPassphrase(identity_id: string): Promise<void> {
  await invoke("forget_identity_passphrase", { request: { identity_id } });
}

export async function preflightComponentAction(component_id: string): Promise<ComponentActionPreflight> {
  return invoke("preflight_component_action", { request: { component_id } });
}

export async function executeComponentAction(action_token: string): Promise<ComponentActionResult> {
  return invoke("execute_component_action", { request: { action_token } });
}

export async function acknowledgeComponentReconnect(action_id: string, results: ComponentReconnectResult[]): Promise<void> {
  await invoke("ack_component_reconnect", { request: { action_id, results } });
}

export async function loadHosts(): Promise<HostCatalogSnapshot> {
  return invoke("load_hosts");
}

export function validateOpenvpnProfile(config: string): Promise<{ credentials: OpenvpnCredentials }> {
  return invoke("validate_openvpn_profile", { config });
}

export async function loadVpnConnections(): Promise<VpnConnectionsSnapshot> {
  return invoke("load_vpn_connections");
}

export async function saveVpnConnection(
  expected_revision: string | null,
  connection: VpnSaveInput,
): Promise<VpnConnectionsSnapshot> {
  return invoke("save_vpn_connection", { request: { expected_revision, connection } });
}

export async function deleteVpnConnection(
  expected_revision: string | null,
  connection_id: string,
): Promise<VpnConnectionsSnapshot> {
  return invoke("delete_vpn_connection", { request: { expected_revision, connection_id } });
}

export async function connectVpn(connection_id: string, target?: VpnOwnerTarget): Promise<VpnActionResult> {
  return invoke("connect_vpn", { request: { connection_id, ...(target ? { target } : {}) } });
}

export async function beginVpnEnrollment(input: VpnEnrollmentInput): Promise<VpnEnrollmentSnapshot> {
  return invoke("begin_vpn_enrollment", { request: input });
}

export async function vpnEnrollmentStatus(enrollment_id: string): Promise<VpnEnrollmentSnapshot> {
  return invoke("vpn_enrollment_status", { request: { enrollment_id } });
}

export async function saveVpnEnrollment(enrollment_id: string, expected_revision: string | null, name: string): Promise<VpnEnrollmentSaveResult> {
  return invoke("save_vpn_enrollment", { request: { enrollment_id, expected_revision, name } });
}

export async function cancelVpnEnrollment(enrollment_id: string): Promise<void> {
  return invoke("cancel_vpn_enrollment", { request: { enrollment_id } });
}

export async function openVpnSignIn(vpn_id: string, target?: VpnOwnerTarget): Promise<void> {
  return invoke("open_vpn_sign_in", { request: { vpn_id, ...(target ? { target } : {}) } });
}

export async function vpnStatus(target?: VpnOwnerTarget): Promise<VpnSnapshot> {
  return target ? invoke("vpn_status", { target }) : invoke("vpn_status");
}

export async function stopVpn(vpn_id: string, target?: VpnOwnerTarget): Promise<VpnActionResult> {
  return invoke("stop_vpn", { request: { vpn_id, ...(target ? { target } : {}) } });
}

export async function updateHosts(
  expected_revision: string | null,
  document: HostCatalogDocument,
): Promise<HostCatalogSnapshot> {
  return invoke("update_hosts", { request: { expected_revision, document } });
}

export async function loadTaskDefinitions(scope: TaskDefinitionScope): Promise<TaskDefinitionCatalog> {
  return invoke("load_task_definitions", { request: { scope } });
}

export async function saveTaskDefinition(
  scope: TaskDefinitionScope,
  definition_id: string,
  expected_revision: string | null,
  definition: TaskDefinition,
): Promise<SavedTaskDefinition> {
  return invoke("save_task_definition", {
    request: { scope, definition_id, expected_revision, definition },
  });
}

export async function removeTaskDefinition(
  scope: TaskDefinitionScope,
  definition_id: string,
  expected_revision: string,
): Promise<void> {
  return invoke("remove_task_definition", {
    request: { scope, definition_id, expected_revision },
  });
}

export async function loadKeybindings(): Promise<KeybindingsSnapshot> {
  return invoke<KeybindingsSnapshot>("load_keybindings");
}

export async function saveKeybindings(
  expected_revision: string | null,
  document: KeybindingsDocument,
): Promise<KeybindingsSnapshot> {
  return invoke<KeybindingsSnapshot>("save_keybindings", {
    request: { expected_revision, document },
  });
}

export type NativeMenuLabels = Record<
  "about" | "commands" | "edit" | "view" | "window" | "help" | "services" | "hide" |
  "hide_others" | "quit" | "undo" | "redo" | "cut" | "copy" | "paste" | "select_all" |
  "fullscreen" | "minimize" | "maximize", string
>;

export async function syncCommandMenu(
  bindings: NativeCommandBinding[],
  labels?: NativeMenuLabels,
): Promise<NativeCommandMenuResult> {
  if (!("__TAURI_INTERNALS__" in window)) return { rejected: [] };
  return invoke("sync_command_menu", { bindings, labels });
}

export async function loadWorkspace(): Promise<WorkspaceSnapshot> {
  return invoke<WorkspaceSnapshot>("load_workspace");
}

export async function updateWorkspace(
  expected_revision: string | null,
  document: WorkspaceDocument,
): Promise<WorkspaceSnapshot> {
  return invoke<WorkspaceSnapshot>("update_workspace", {
    request: { expected_revision, document },
  });
}

export async function probeSshHost(
  target: ConnectionTarget,
  attempt_id: string,
  onPrompt: (prompt: SshPrompt) => void,
  components_only = false,
): Promise<RemoteIdentity> {
  const channel = new Channel<SshPrompt>();
  channel.onmessage = onPrompt;
  return invoke<RemoteIdentity>("probe_ssh_host", {
    request: { target, attempt_id, ...(components_only ? { components_only: true } : {}) },
    on_prompt: channel,
  });
}

export async function sshConnectionStatus(target: ConnectionTarget): Promise<SshConnectionStatus> {
  return invoke("ssh_connection_status", { request: { target } });
}

export async function sshReachability(target: ConnectionTarget): Promise<SshReachability> {
  return invoke("ssh_reachability", { request: { target } });
}

export async function disconnectSshHost(
  targets: readonly ConnectionTarget[],
  retained_targets?: readonly ConnectionTarget[],
): Promise<void> {
  return invoke("disconnect_ssh_host", { request: { targets, retained_targets } });
}

export async function installRemoteAgent(
  target: ConnectionTarget,
  attempt_id: string,
  onPrompt: (prompt: SshPrompt) => void,
  onProgress: (progress: RemoteAgentInstallProgress) => void,
): Promise<RemoteAgentInstallResult> {
  const channel = new Channel<SshPrompt>();
  channel.onmessage = onPrompt;
  const progress_channel = new Channel<RemoteAgentInstallProgress>();
  progress_channel.onmessage = onProgress;
  return invoke<RemoteAgentInstallResult>("install_remote_agent", {
    request: { target, attempt_id },
    on_prompt: channel,
    on_progress: progress_channel,
  });
}

export async function updateComponents(
  request: ComponentUpdateRequest,
  onPrompt: (prompt: SshPrompt) => void,
  onProgress: (progress: ComponentUpdateProgress) => void,
): Promise<ComponentUpdateHostResult[]> {
  const on_prompt = new Channel<SshPrompt>();
  on_prompt.onmessage = onPrompt;
  const on_progress = new Channel<ComponentUpdateProgress>();
  on_progress.onmessage = onProgress;
  return invoke("update_components", { request, on_prompt, on_progress });
}

export async function cancelComponentUpdate(attempt_id: string): Promise<void> {
  return invoke("cancel_component_update", { request: { attempt_id } });
}

export async function checkRemoteCtmuxRestart(
  target: ConnectionTarget,
  attempt_id: string,
  onPrompt: (prompt: SshPrompt) => void,
): Promise<RemoteIdentity> {
  const channel = new Channel<SshPrompt>();
  channel.onmessage = onPrompt;
  return invoke<RemoteIdentity>("probe_ssh_host", {
    request: { target, attempt_id, restart_check: true },
    on_prompt: channel,
  });
}

export async function restartRemoteCtmux(
  target: ConnectionTarget,
  attempt_id: string,
  onPrompt: (prompt: SshPrompt) => void,
): Promise<RemoteCtmuxRestartResult> {
  const channel = new Channel<SshPrompt>();
  channel.onmessage = onPrompt;
  return invoke<RemoteCtmuxRestartResult>("restart_remote_ctmux", {
    request: { target, attempt_id },
    on_prompt: channel,
  });
}

export async function respondSshPrompt(
  attempt_id: string,
  prompt_id: string,
  response: string | null,
): Promise<void> {
  await invoke("respond_ssh_prompt", {
    request: { attempt_id, prompt_id, response },
  });
}

export async function cancelSshProbe(attempt_id: string): Promise<void> {
  await invoke("cancel_ssh_probe", { request: { attempt_id } });
}

export async function forgetSshCredentials(
  target: ConnectionTarget,
): Promise<void> {
  await invoke("forget_ssh_credentials", { request: { target } });
}

export async function configurePortForward(
  target: ConnectionTarget,
  forward: LocalPortForward,
  enabled: boolean,
): Promise<PortForwardStatus> {
  return invoke("configure_port_forward", {
    request: { target, forward, enabled },
  });
}

export async function listPortForwards(
  target: ConnectionTarget,
): Promise<PortForwardStatus[]> {
  return invoke("list_port_forwards", { request: { target } });
}

export async function listRemoteListeners(
  target: ConnectionTarget,
  passive = false,
): Promise<TcpListenerCatalog> {
  return invoke("list_remote_listeners", { request: { target, passive } });
}

export async function checkLocalPort(
  port: number,
  protocol: PortForwardProtocol = "tcp",
): Promise<LocalPortAvailability> {
  return invoke("check_local_port", { request: { port, protocol } });
}

export interface OpenAttachmentResult {
  attached: OpenAttachmentResponse;
  close(): void;
}

export async function listSessions(
  target: ConnectionTarget,
): Promise<SessionListResponse> {
  const response = await invoke<SessionListResponse>("list_sessions", {
    request: { target },
  });
  return {
    ...response,
    sessions: response.sessions.map((session) => ({ ...session, target })),
  };
}

export async function inspectKnownSessions(
  target: ConnectionTarget,
  session_ids: string[],
): Promise<SessionInspection[]> {
  const results = await invoke<SessionInspection[]>("inspect_known_sessions", {
    request: { target, session_ids },
  });
  return results.map((result) => ({
    ...result,
    session: result.session ? { ...result.session, target } : null,
  }));
}

export async function listSshConfigHosts(): Promise<SshConfigHostCatalog> {
  return invoke<SshConfigHostCatalog>("list_ssh_config_hosts");
}

export async function listTailscaleDevices(): Promise<TailscaleDeviceCatalog> {
  return invoke<TailscaleDeviceCatalog>("list_tailscale_devices");
}

export async function listSshIdentityFiles(): Promise<SshIdentityFileCatalog> {
  return invoke<SshIdentityFileCatalog>("list_ssh_identity_files");
}

export async function saveSshConfigHost(
  request: SshHostDefinition,
): Promise<SaveSshConfigHostResponse> {
  return invoke<SaveSshConfigHostResponse>("save_ssh_config_host", { request });
}

export async function createSession(
  request: CreateSessionRequest,
): Promise<SessionSummary> {
  const session = await invoke<SessionSummary>("create_session", { request });
  return { ...session, target: request.target };
}

export async function killSession(request: KillSessionRequest): Promise<void> {
  await invoke("kill_session", { request });
}

export async function renameSession(request: RenameSessionRequest): Promise<SessionSummary> {
  const session = await invoke<SessionSummary>("rename_session", { request });
  return { ...session, target: request.target };
}

export async function restartLocalDaemon(): Promise<RestartLocalDaemonResponse> {
  return invoke<RestartLocalDaemonResponse>("restart_local_daemon");
}

export async function closeAttachmentWindow(quit = false): Promise<void> {
  await invoke("close_attachment_window", { quit });
}

const ATTACHMENT_DELIVERY_CHECK_MS = 5_000;
const ATTACHMENT_DELIVERY_TIMEOUT_MS = 30_000;

function unregisterChannel(id: number): void {
  const ipc = (window as Window & {
    __TAURI_INTERNALS__?: { unregisterCallback(id: number): void };
  }).__TAURI_INTERNALS__;
  ipc?.unregisterCallback(id);
}

export async function openAttachment(
  request: OpenAttachmentRequest,
  onEvent: (event: AttachmentEvent) => void,
  signal?: AbortSignal,
  onDeliveryStalled?: () => void,
): Promise<OpenAttachmentResult> {
  signal?.throwIfAborted();
  const channel = new Channel<AttachmentEvent>();
  const opening = new Channel<string>();
  let opening_id: string | null = null;
  let opening_complete = false;
  let cancellation_sent = false;
  let closed = false;
  let unregistered = false;
  let delivery_check: ReturnType<typeof setInterval> | undefined;
  let last_check_at = 0;
  let silent_ms = 0;
  let received = false;

  const resetDeliveryClock = () => {
    silent_ms = 0;
    last_check_at = Date.now();
  };
  const stop = () => {
    if (closed) return false;
    closed = true;
    if (delivery_check !== undefined) {
      clearInterval(delivery_check);
      document.removeEventListener("visibilitychange", resetDeliveryClock);
    }
    signal?.removeEventListener("abort", abort);
    channel.onmessage = () => {};
    return true;
  };
  const close = () => {
    stop();
    if (unregistered) return;
    unregistered = true;
    unregisterChannel(channel.id);
  };
  const cancelOpening = () => {
    if (!signal?.aborted || opening_complete || opening_id === null || cancellation_sent) return;
    cancellation_sent = true;
    // The open's response remains authoritative, including a connection that
    // completed just before cancellation. Its caller discards stale results.
    void invoke("cancel_attachment_open", {
      request: { attachment_id: opening_id },
    }).catch(() => undefined);
  };
  const abort = () => {
    close();
    cancelOpening();
  };
  channel.onmessage = (event) => {
    received = true;
    if (event.event_type === "attachment_exited" || event.event_type === "attachment_error") {
      // Tauri unregisters the ordered callback on its end marker. Stop
      // holding the renderer as soon as the final event arrives.
      stop();
    }
    onEvent(event);
  };
  opening.onmessage = (attachment_id) => {
    opening_id = attachment_id;
    cancelOpening();
  };
  signal?.addEventListener("abort", abort, { once: true });
  try {
    const attached = await invoke<OpenAttachmentResponse>("open_attachment", {
      request: { ...request, cache_host_key: targetKey(request.target) },
      on_event: channel,
      on_opening: opening,
    });
    if (!closed && onDeliveryStalled) {
      resetDeliveryClock();
      document.addEventListener("visibilitychange", resetDeliveryClock);
      delivery_check = setInterval(() => {
        const now = Date.now();
        if (document.hidden || received) silent_ms = 0;
        // Native statistics arrive every 500 ms while visible and every
        // second while hidden. Ignore elapsed time when a timer was delayed by
        // sleep or throttling.
        else silent_ms += Math.min(ATTACHMENT_DELIVERY_CHECK_MS, Math.max(0, now - last_check_at));
        received = false;
        last_check_at = now;
        if (silent_ms >= ATTACHMENT_DELIVERY_TIMEOUT_MS) {
          close();
          onDeliveryStalled();
        }
      }, ATTACHMENT_DELIVERY_CHECK_MS);
    }
    return {
      attached: {
        ...attached,
        session: {
          ...attached.session,
          target: request.target.kind === "ssh" && attached.session.target?.kind === "ssh"
            ? { ...request.target, remote_info: attached.session.target.remote_info ?? request.target.remote_info }
            : request.target,
        },
      },
      close,
    };
  } catch (error) {
    close();
    throw error;
  } finally {
    opening_complete = true;
    opening.onmessage = () => {};
    unregisterChannel(opening.id);
  }
}

export async function sendInput(
  request: AttachmentInputRequest,
): Promise<void> {
  await invoke("send_input", { request });
}

export async function resizeAttachment(
  request: AttachmentResizeRequest,
): Promise<void> {
  await invoke("resize_attachment", { request });
}

export async function acquireAttachmentLease(
  request: AttachmentLeaseRequest,
): Promise<void> {
  await invoke("acquire_attachment_lease", { request });
}

export async function respondAttachmentInput(
  request: AttachmentInputDecisionRequest,
): Promise<void> {
  await invoke("respond_attachment_input", { request });
}

export async function resizeAttachmentDivider(
  request: AttachmentDividerResizeRequest,
): Promise<void> {
  await invoke("resize_attachment_divider", { request });
}

export async function resizeAttachmentPane(
  request: AttachmentPaneResizeRequest,
): Promise<void> {
  await invoke("resize_attachment_pane", { request });
}

export async function setAttachmentViewZoom(
  request: AttachmentViewZoomRequest,
): Promise<void> {
  await invoke("set_attachment_view_zoom", { request });
}

export async function releaseAttachmentLease(
  request: AttachmentLeaseRequest,
): Promise<void> {
  await invoke("release_attachment_lease", { request });
}

export async function acknowledgeAttachmentEvent(
  request: AttachmentAckRequest,
): Promise<void> {
  await invoke("acknowledge_attachment_event", { request });
}

export async function detachAttachment(
  request: AttachmentIdRequest,
): Promise<void> {
  await invoke("detach_attachment", { request });
}

export async function requestAttachmentCheckpoint(
  request: AttachmentIdRequest & { history_rows?: number; find_id?: number },
): Promise<void> {
  await invoke("request_attachment_checkpoint", { request });
}

export function attachmentHistoryFind(
  request: AttachmentIdRequest & { find_id: number; action: HistoryFindAction },
): Promise<HistoryFindResponse> {
  return invoke("attachment_history_find", { request });
}

export async function setAttachmentDeliveryMode(request: AttachmentDeliveryRequest): Promise<void> {
  await invoke("set_attachment_delivery_mode", { request });
}

export async function setNativeWindowTitle(title: string): Promise<void> {
  if (typeof window === "undefined" || !("__TAURI_INTERNALS__" in window)) {
    return;
  }
  await getCurrentWindow().setTitle(title);
}

export async function taskRequest(request: import("./types").TaskRequest): Promise<import("./types").TaskResponse> {
  return invoke("task_request", { request });
}

export async function watchTaskLogs(
  task_id: string,
  after_sequence: string | null,
  onEvent: (event: import("./types").TaskLogEvent) => void,
  signal: AbortSignal,
): Promise<string> {
  signal.throwIfAborted();
  const channel = new Channel<import("./types").TaskLogEvent>();
  let stopped = false;
  const stop = () => {
    if (stopped) return false;
    stopped = true;
    signal.removeEventListener("abort", release);
    channel.onmessage = () => {};
    return true;
  };
  const release = () => {
    if (stop()) unregisterChannel(channel.id);
  };
  channel.onmessage = (event) => {
    try { onEvent(event); }
    finally {
      if (event.event_type === "log") {
        void invoke("acknowledge_task_log", { subscriptionId: event.subscription_id, sequence: event.sequence }).catch(() => undefined);
      } else {
        stop();
      }
    }
  };
  signal.addEventListener("abort", release, { once: true });
  try {
    return await invoke("watch_task_logs", { request: { task_id, after_sequence }, onEvent: channel });
  } catch (error) {
    release();
    throw error;
  }
}

export async function cancelTaskLogs(subscription_id: string): Promise<void> {
  return invoke("cancel_task_logs", { subscriptionId: subscription_id });
}

export async function restartTaskDaemon(): Promise<void> {
  await invoke("restart_task_daemon");
}

export async function editPane(target: ConnectionTarget, terminal_id: string, action: import("./types").PaneAction,
  source?: import("./types").SessionView, destination?: import("./types").SessionView): Promise<import("./types").PaneReceipt> {
  const guard = (view?: import("./types").SessionView) =>
    view && { view_id: view.view_id, expected_revision: view.revision };
  return invoke("edit_pane", { request: { target, terminal_id, action, source: guard(source), destination: guard(destination) } });
}

export async function sessionView(target: ConnectionTarget, action: import("./types").ViewAction): Promise<import("./types").SessionView | null> {
  return invoke("session_view", { request: { target, action } });
}

export function sessionArchive(action: import("./types").ArchiveAction): Promise<import("./types").ArchiveResponse> {
  return invoke("session_archive", { request: { action } });
}


export function sessionCache(action: import("./types").SessionCacheAction): Promise<import("./types").SessionCacheResponse> {
  return invoke("session_cache", { request: { action } });
}
