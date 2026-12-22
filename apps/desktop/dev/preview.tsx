import { createRoot } from "react-dom/client";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { Channel, InvokeArgs } from "@tauri-apps/api/core";
import { targetKey } from "../src/features/targets/targets";
import type {
  AttachmentDividerResizeRequest,
  AttachmentEvent,
  AttachmentIdRequest,
  AttachmentInputRequest,
  AttachmentLeaseRequest,
  AttachmentResizeRequest,
  AttachmentViewZoomRequest,
  BundleChannel,
  CheckpointEvent,
  ConnectionTarget,
  ComponentBundleSelection,
  ComponentBundlePhase,
  ComponentUpdateProgress,
  ComponentUpdateRequest,
  CreateSessionRequest,
  HostCatalogDocument,
  HostCatalogSnapshot,
  KeybindingsDocument,
  LocalPortForward,
  OpenAttachmentRequest,
  PortForwardStatus,
  RenameSessionRequest,
  SavedTaskDefinition,
  SessionSummary,
  SessionView,
  TaskDefinition,
  TaskDefinitionScope,
  TaskLogEvent,
  TaskRequest,
  TerminalSize,
  ViewAction,
  WorkspaceDocument,
  WorkspaceSnapshot,
  VpnSaveInput,
  VpnEnrollmentInput,
  VpnEnrollmentSnapshot,
  TailscaleVpnConnection,
  VpnConnectionsSnapshot,
  VpnStatus,
  VpnSnapshot,
} from "../src/lib/types";
import {
  previewDefinitions,
  previewFindContent,
  previewHostCatalog,
  previewOutput,
  previewSessions,
  previewShell,
  previewSplitView,
  previewTasks,
  previewTargets,
  previewWorkspace,
  routeDevelopmentSessions,
} from "./fixtures";
import { previewComponentVersions, previewComponentBundles, previewReplacementStatus } from "./aboutFixtures";
import { previewRuntime, previewUpdateCatalog, sample_builds } from "./runtimeFixtures";
import { previewCredentials, previewIdentityFiles } from "./credentialsFixtures";
import { previewCredentialMode, previewVpnMonitor, previewVpnSummary } from "./vpnFixtures";

// This entry is intentionally absent from index.html and the production build.
// The official Tauri mocks intercept every IPC call; nothing reaches a daemon,
// SSH connection, shell process, or the real persisted workspace.
if (!import.meta.env.DEV) throw new Error("The sample workspace is development-only.");

const params = new URLSearchParams(location.search);
const view_param = params.get("view");
const initial_view = view_param === "tasks" || view_param === "ports" || view_param === "vpn" ? view_param : "sessions";
const workbench = params.get("workbench");
let split_view = workbench === "notifications" || workbench === "find" ? previewSplitView : null;
const about_param = new URLSearchParams(location.search).get("about");
const credentials_param = new URLSearchParams(location.search).get("credentials");
let credentials = previewCredentials();
const identity_files = previewIdentityFiles();
if (credentials_param === "empty") {
  credentials.credentials = [];
  identity_files.identity_files = [];
}
if (credentials_param === "partial") {
  identity_files.keychain_available = false;
  identity_files.keychain_message = "Keychain is locked. Unlock it, then refresh.";
  identity_files.identity_files.forEach((file) => { file.passphrase_state = file.encrypted === false ? "not_required" : "unknown"; });
  credentials.credentials = credentials.credentials.filter((credential) => credential.storage !== "keychain");
  credentials.sources[0] = { source: "keychain", state: "unavailable", message: "Keychain is locked. Unlock it, then refresh." };
}
if (credentials_param === "import") {
  credentials.metadata_import_required = true;
  identity_files.metadata_import_required = true;
  credentials.credentials = credentials.credentials.filter((credential) => credential.storage !== "keychain");
  identity_files.identity_files.forEach((file) => {
    file.passphrase_state = file.encrypted === false ? "not_required" : "unknown";
    file.key_type = null;
    file.fingerprint = null;
  });
}
const component_versions = previewComponentVersions();
const component_bundles = previewComponentBundles();
const runtime = previewRuntime(component_bundles, component_versions, about_param === "partial");
if (about_param === "partial") {
  const daemon = component_versions.components.find((row) => row.component === "ctmuxd")!;
  daemon.running = null;
  daemon.status = "unavailable";
  daemon.restart_required = false;
  daemon.restart_supported = false;
  daemon.action = null;
  daemon.error = "The running ctmuxd did not respond before the check timed out.";
}
if (about_param === "legacy") {
  const daemon = component_versions.components.find((row) => row.component === "ctl-taskd")!;
  daemon.running = { version: null, source_revision: null, source_fingerprint: null, dirty: null, protocols: [] };
  daemon.status = "unknown";
  daemon.legacy_protocols = [{ name: "task", version: 3 }];
  const agent = component_versions.components.find((row) => row.component === "ctl_agent")!;
  agent.running = { ...agent.installed!, source_fingerprint: null, dirty: null };
  agent.status = "unknown";
  agent.restart_required = false;
}
let workspace: WorkspaceSnapshot = {
  revision: "preview-1",
  document: previewWorkspace(initial_view, workbench === "orientation"),
};
const connectedHosts = new Set(["dev-server"]);
const pausedHosts = new Set<string>();
const connectionKey = (target: ConnectionTarget) => target.kind === "ssh" ? target.destination : "local";
let hosts: HostCatalogSnapshot = { revision: "preview-hosts-1", document: previewHostCatalog() };
const ssh_config_hosts = [{ destination: "dev-server" }, { destination: "staging" }, { destination: "research" }];
let revision = 1;
let sessions = structuredClone(previewSessions);
let tasks = structuredClone(previewTasks);
let definitions = structuredClone(previewDefinitions);
let keybindings: KeybindingsDocument = { schema_version: 1, overrides: [] };
const attachments = new Map<string, {
  channel: Channel<AttachmentEvent>;
  owns_layout: boolean;
  sequence: number;
  session: SessionSummary;
  uploaded_bytes: number;
  downloaded_bytes: number;
}>();
const forwards = new Map<string, PortForwardStatus>();
let vpn_connections: VpnConnectionsSnapshot = {
  revision: "preview-vpn-1",
  connections: [{
    connection_id: "sample-vpn", name: "Office", url: "https://vpn.example.com",
    username: "sample", has_password: true, auth_method: null, target_ip: null,
  }, {
    connection_id: "research-vpn", name: "Research", url: "https://research.example.com",
    username: "researcher", has_password: true, auth_method: null, target_ip: null,
  }, {
    provider: "openvpn", connection_id: "studio-vpn", name: "Studio", has_credentials: false, credential_mode: "inline",
  }, {
    provider: "tailscale", connection_id: "tailnet-vpn", name: "Tailnet", hostname: "ctmux-preview", accept_routes: false,
  }],
};
const stopped_vpn: VpnStatus = {
  state: "stopped", running: false, connection_id: null, endpoint: null, container_name: null,
  vpn_url: null, username: null,
};
const vpn_param = params.get("vpn");
const vpn_routes = vpn_param === "routes" || vpn_param === "offline";
const vpn_overview = vpn_param === "overview" || vpn_param === "routes";
if (vpn_routes) {
  routeDevelopmentSessions(hosts.document, sessions, "sample-vpn");
  vpn_connections.connections.push({
    provider: "openvpn", connection_id: "engineering-vpn", name: "Product engineering network",
    has_credentials: true, credential_mode: "required",
  });
}
if (vpn_param === "empty") vpn_connections.connections = [];
const vpn_snapshot: VpnSnapshot = {
  supports_multiple: vpn_param !== "legacy",
  supports_tailscale_enrollment: vpn_param !== "legacy",
  supported_providers: vpn_param === "legacy" ? ["openconnect"] : ["openconnect", "tailscale", "openvpn"],
  connections: [],
};
const vpn_monitor = previewVpnMonitor(vpn_param, vpn_snapshot);
const tailnet_account = { tailnet: "example.test", username: "sample" };
const signed_in_tailnets = new Set<string>();
const vpn_enrollments = new Map<string, { connection: TailscaleVpnConnection; created_at: number; adopted: boolean }>();
const enrollment_param = new URLSearchParams(location.search).get("enrollment");
let next_vpn_port = 49160;
if (vpn_routes || ["overview", "connected", "release", "external", "legacy", "multiple"].includes(vpn_param ?? "")) {
  const external = vpn_param === "external" || vpn_param === "legacy";
  vpn_snapshot.connections.push({
    vpn_id: external ? "preview-external" : "sample-vpn", state: "connected", running: true,
    ...(vpn_param === "release" && { shared_container: true, locally_connected: true }),
    connection_id: external ? null : "sample-vpn", vpn_url: "https://vpn.example.com", username: "sample",
    endpoint: "socks5h://127.0.0.1:49152", container_name: "preview-vpn",
  });
}
if (vpn_param === "multiple") {
  vpn_snapshot.connections.push({
    vpn_id: "research-external", state: "connected", running: true, connection_id: null,
    vpn_url: "https://research.example.com", username: "researcher",
    endpoint: "socks5h://127.0.0.1:49153", container_name: "preview-research-vpn",
  });
}

if (vpn_overview) {
  vpn_snapshot.connections.push({
    vpn_id: "research-vpn", state: "connected", running: true, connection_id: "research-vpn",
    shared_container: true, locally_connected: false, endpoint: "socks5h://127.0.0.1:49153", container_name: "preview-shared",
  });
}

if (vpn_overview || vpn_param === "tailscale-sign-in" || vpn_param === "tailscale-connected") {
  const connected = vpn_param === "tailscale-connected";
  if (connected) signed_in_tailnets.add("tailnet-vpn");
  vpn_snapshot.connections.push({
    provider: "tailscale", vpn_id: "tailnet-vpn", connection_id: "tailnet-vpn",
    ...(vpn_param === "tailscale-sign-in" && { shared_container: true, locally_connected: true }),
    state: connected ? "connected" : "starting", running: connected, hostname: "ctmux-preview",
    ...(connected ? tailnet_account : { tailnet: null, username: null }),
    auth_url: connected ? null : "https://login.tailscale.com/a/examplePreview",
    message: connected ? null : "Sign in to finish connecting.",
    endpoint: connected ? "socks5h://127.0.0.1:49154" : null, container_name: "preview-tailscale",
  });
}

function request<T>(payload: InvokeArgs | undefined): T {
  return (payload as { request: T }).request;
}

function channel<T>(payload: InvokeArgs | undefined, key: string): Channel<T> {
  return (payload as Record<string, unknown>)[key] as Channel<T>;
}

function sameTarget(left: ConnectionTarget, right: ConnectionTarget): boolean {
  return left.kind === "local"
    ? right.kind === "local"
    : right.kind === "ssh" && left.destination === right.destination;
}

function encodeOutput(bytes: Uint8Array): string {
  return btoa(Array.from(bytes, (byte) => String.fromCharCode(byte)).join(""));
}

function emitOutput(attachment_id: string, text: string): void {
  const attachment = attachments.get(attachment_id);
  if (!attachment) return;
  const bytes = new TextEncoder().encode(text);
  const start = attachment.sequence;
  attachment.sequence += bytes.length;
  attachment.downloaded_bytes += bytes.length + 64;
  attachment.channel.onmessage({
    event_type: "output",
    attachment_id,
    event_id: `${attachment_id}:${attachment.sequence}`,
    sequence_start: String(start),
    sequence_end: String(attachment.sequence),
    data_base64: encodeOutput(bytes),
  });
}

function emitSplitCheckpoint(
  on_event: Channel<AttachmentEvent>, attachment_id: string, session: SessionSummary,
  terminal_size: TerminalSize, secondary: boolean,
): void {
  const find_content = workbench === "find" ? previewFindContent(secondary) : null;
  const output = find_content?.screen ?? (secondary ? "Build log\r\n\r\nBuild finished successfully.\r\n" : previewOutput(session));
  const lines = find_content?.rows.map((row) => row.text) ?? [];
  const retained_bytes = String(new TextEncoder().encode(lines.join("\n")).length);
  const snapshot_id = `sample-history-${attachment_id}`;
  const scrollback_limit = "10000";
  const checkpoint_event: CheckpointEvent = {
    event_type: "checkpoint", attachment_id, event_id: `sample-checkpoint-${attachment_id}`,
    checkpoint: {
      format: "vt", format_version: 1, terminal_size, sequence: "0",
      payload_base64: encodeOutput(new TextEncoder().encode(output)), input_prefix_base64: "",
    },
    history: {
      format: "lines", format_version: 1, sequence: "0", generation: "0", revision: "0",
      retained_bytes, lines: [], truncated: !find_content && secondary,
    },
    history_gap: false,
  };
  if (find_content) checkpoint_event.history_manifest = {
    snapshot_id, sequence: "0", generation: "0", revision: "0",
    total_rows: String(lines.length), total_bytes: retained_bytes, total_lines: String(lines.length),
    first_line: "0", truncated: false, content_hash: "sample-history", scrollback_limit,
  };
  on_event.onmessage(checkpoint_event);
  if (find_content) on_event.onmessage({
    event_type: "history_synced", attachment_id, snapshot_id, scrollback_limit,
    checkpoint: checkpoint_event.checkpoint, history: { ...checkpoint_event.history, lines },
    rows: find_content.rows, history_gap: false,
  });
}

if (workbench === "find") {
  window.addEventListener("ctmux-preview:append-find-output", (event) => {
    const append_latest = event instanceof CustomEvent && event.detail === "latest";
    const output = append_latest
      ? Array.from({ length: previewSplitView.canvas_size.rows }, (_, index) => `Build result ${index + 1}: passed\r\n`).join("") +
        "\x1b[32mPreview build complete.\x1b[0m\r\n"
      : "\x1b[33mcache miss\x1b[0m: live rebuild\r\n";
    const build_log_id = previewSplitView.terminals[1].terminal_id;
    for (const [attachment_id, { session }] of attachments) {
      if (session.terminal_id === build_log_id) emitOutput(attachment_id, output);
    }
  });
}

function requireSession(session_id: string): SessionSummary {
  const session = sessions.find((item) => item.session_id === session_id);
  if (!session) throw new Error("This sample session no longer exists. Reload to reset the preview.");
  return session;
}

function publishSplitView(view: SessionView, resize?: AttachmentDividerResizeRequest) {
  const { panes, canvas_size, zoomed_terminal_id } = view;
  const terminals = view.terminals.map((terminal) => {
    const pane = panes.find((item) => item.terminal_id === terminal.terminal_id)!;
    const terminal_size = terminal.terminal_id === zoomed_terminal_id
      ? canvas_size : { ...canvas_size, columns: pane.columns, rows: pane.rows };
    return { ...terminal, terminal_size };
  });
  split_view = { ...view, terminals, revision: String(++revision) };
  if (resize) {
    const { attachment_id, request_id } = resize;
    attachments.get(attachment_id)?.channel.onmessage({
      event_type: "pane_resize_result", attachment_id, request_id, view: split_view, error: null,
    });
  }
  for (const [id, attachment] of attachments) {
    if (attachment.session.view_id !== split_view.view_id) continue;
    attachment.channel.onmessage({ event_type: "view_changed", attachment_id: id, view: split_view });
    const next = terminals.find((item) => item.terminal_id === attachment.session.terminal_id)?.terminal_size;
    const old = attachment.session.terminal_size;
    if (!next || (old.columns === next.columns && old.rows === next.rows)) continue;
    attachment.session = { ...attachment.session, terminal_size: next };
    attachment.channel.onmessage({
      event_type: "pty_geometry_changed", attachment_id: id, event_id: `geometry-${++revision}`,
      terminal_size: next, observed_sequence: String(attachment.sequence),
    });
  }
}

mockWindows("main");
mockIPC((command, payload) => {
  switch (command) {
    case "list_saved_credentials":
      if (credentials_param === "error") throw new Error("The credential inventory could not be refreshed.");
      return structuredClone({ ...credentials, checked_at_ms: Date.now() });
    case "import_credential_metadata":
      credentials = previewCredentials();
      Object.assign(identity_files, previewIdentityFiles());
      return;
    case "forget_saved_credential": {
      const { credential_id } = request<{ credential_id: string }>(payload);
      const credential = credentials.credentials.find((item) => item.credential_id === credential_id);
      if (!credential || credential.storage !== "keychain") throw new Error("This saved credential is no longer available.");
      credentials = { ...credentials, credentials: credentials.credentials.filter((item) => item.credential_id !== credential_id) };
      return;
    }
    case "list_credential_identity_files":
      if (credentials_param === "error") throw new Error("Identity files could not be refreshed.");
      return structuredClone({ ...identity_files, checked_at_ms: Date.now() });
    case "save_identity_passphrase": {
      const { path } = request<{ path: string }>(payload);
      const file = identity_files.identity_files.find((item) => item.path === path);
      if (!file) throw new Error("Identity file is no longer available.");
      file.passphrase_state = "saved";
      return;
    }
    case "forget_identity_passphrase": {
      const { identity_id } = request<{ identity_id: string }>(payload);
      const file = identity_files.identity_files.find((item) => item.identity_id === identity_id);
      if (file) file.passphrase_state = file.encrypted ? "not_saved" : "not_required";
      return;
    }
    case "get_component_bundles":
      return structuredClone(component_bundles);
    case "about_runtime_status":
      return runtime.status((payload as { host_id: string | null }).host_id);
    case "fetch_about_runtime_target": {
      const { target_triple, channel, attempt_id } = payload as { target_triple: string; channel: BundleChannel; attempt_id: string };
      return runtime.fetch(target_triple, channel, attempt_id);
    }
    case "sync_about_runtime": {
      const { host_id, attempt_id } = payload as { host_id: string | null; attempt_id: string };
      return runtime.sync(host_id, attempt_id);
    }
    case "cancel_component_update":
      return runtime.cancel(request<{ attempt_id: string }>(payload).attempt_id);
    case "check_component_updates":
      return previewUpdateCatalog(request<{ channel: BundleChannel | null }>(payload).channel ?? "stable");
    case "component_update_checkout_available":
      return true;
    case "update_components":
      return runtime.install(request<ComponentUpdateRequest>(payload), (event) => channel<ComponentUpdateProgress>(payload, "on_progress").onmessage(event));
    case "select_component_bundle": {
      const selection = request<ComponentBundleSelection>(payload);
      const bundle = component_bundles.bundles.find((item) => item.bundle_id === selection.bundle_id && item.target_triple === selection.target_triple);
      const field = selection.purpose === "local" ? "local_use" : "upload_use";
      if (!bundle || bundle[field] === "unavailable") throw new Error("This build cannot be selected for that use.");
      channel<ComponentBundlePhase>(payload, "on_progress").onmessage("verifying");
      channel<ComponentBundlePhase>(payload, "on_progress").onmessage("selecting");
      component_bundles.bundles = component_bundles.bundles.map((item) => {
        const same_profile = selection.purpose === "local" ? item.local_use !== "unavailable" : item.target_triple === selection.target_triple;
        return same_profile ? { ...item, [field]: item.bundle_id === bundle.bundle_id ? "selected" : item[field] === "selected" ? "available" : item[field] } : item;
      });
      if (selection.purpose === "local") runtime.selectLocal(bundle);
      return { ...selection, services_preserved: true };
    }
    case "get_desktop_build":
      return { channel: "nightly", version: sample_builds.current.version, source_revision: sample_builds.current.source_revision };
    case "get_updater_build":
      return { version: "0.1.5", channel: "nightly", source_revision: sample_builds.current.source_revision };
    case "get_component_versions":
      return structuredClone(component_versions);
    case "preflight_component_action": {
      const { component_id } = request<{ component_id: string }>(payload);
      const row = component_versions.components.find((item) => item.component_id === component_id);
      if (!row?.action || !row.installed) throw new Error("This component does not support a managed action.");
      if (row.component === "ctl-taskd" && tasks.some((task) => task.active_run)) throw new Error("Stop active tasks before restarting ctl-taskd.");
      const terminal_sessions = row.component === "ctmuxd" ? sessions.filter((session) => (session.target.kind === "local") === (row.location === "local")).length : null;
      const description = row.component === "ctld" ? `Stops ${vpn_snapshot.connections.length} managed VPN connections and may interrupt SSH connections and port forwards.`
        : row.component === "ctl_agent" ? "Reconnects this app’s terminal connections to this remote environment. Remote sessions keep running."
        : row.component === "ctl-taskd" ? "Restarts ctl-taskd. Saved task definitions and drafts are retained."
        : row.location === "local" ? "Terminates every local ctmux session, including sessions opened by other apps. This cannot be undone."
        : "Terminates every ctmux session for this remote environment, including sessions opened by other clients. This cannot be undone.";
      return { action_token: `preview-action-${component_id}`, component_id, component: row.component, location: row.location, host_id: row.host_id, label: row.label, action: row.action, running: row.running, available: row.installed,
        impact: { ssh_connections: null, port_forwards: null, vpn_connections: row.component === "ctld" ? vpn_snapshot.connections.length : null, terminal_sessions, description } };
    }
    case "execute_component_action": {
      const { action_token } = request<{ action_token: string }>(payload);
      const row = component_versions.components.find((item) => `preview-action-${item.component_id}` === action_token);
      const replacement = row?.installed;
      if (!row?.action || !replacement) throw new Error("Check the component again before continuing.");
      return new Promise((resolve, reject) => setTimeout(() => {
        if (about_param === "restart-error") { reject(new Error("The replacement did not become ready. Refresh versions to check its state.")); return; }
        row.running = replacement;
        row.status = previewReplacementStatus(replacement);
        row.restart_required = false;
        row.legacy_protocols = [];
        if (row.component === "ctld") vpn_snapshot.connections = [];
        resolve({ component_id: row.component_id, component: row.component, location: row.location, host_id: row.host_id, action: row.action, running: row.running, detail: null });
      }, 1200));
    }
    case "ack_component_reconnect":
      return;
    case "load_workspace":
      return structuredClone(workspace);
    case "update_workspace":
      workspace = { revision: `preview-${++revision}`, document: request<{ document: WorkspaceDocument }>(payload).document };
      return structuredClone(workspace);
    case "load_hosts":
      return structuredClone(hosts);
    case "validate_openvpn_profile":
      return { credentials: previewCredentialMode((payload as { config: string }).config) };
    case "load_vpn_connections":
      vpn_monitor.profilesLoaded();
      return structuredClone(vpn_connections);
    case "begin_vpn_enrollment": {
      const input = request<VpnEnrollmentInput>(payload);
      const enrollment_id = crypto.randomUUID();
      const connection_id = crypto.randomUUID();
      const connection: TailscaleVpnConnection = { ...input, provider: "tailscale", connection_id };
      vpn_enrollments.set(enrollment_id, { connection, created_at: Date.now(), adopted: false });
      const status: VpnStatus = { ...stopped_vpn, provider: "tailscale", vpn_id: connection_id, connection_id,
        state: "starting", hostname: input.hostname ?? "ctmux-preview", message: "Starting Tailscale…" };
      vpn_snapshot.connections.push(status);
      return { enrollment_id, connection_id, status, error: null } satisfies VpnEnrollmentSnapshot;
    }
    case "vpn_enrollment_status": {
      const { enrollment_id } = request<{ enrollment_id: string }>(payload);
      const draft = vpn_enrollments.get(enrollment_id);
      if (!draft) throw new Error("This sign-in was canceled.");
      const status = vpn_snapshot.connections.find((item) => item.connection_id === draft.connection.connection_id)!;
      if (enrollment_param === "failure") return { enrollment_id, connection_id: draft.connection.connection_id, status,
        error: { code: "vpn_failed", message: "Could not start Tailscale. Check that your container engine is running." } };
      if (Date.now() - draft.created_at > 1500 && status.state !== "connected" && enrollment_param !== "starting") {
        status.auth_url = "https://login.tailscale.com/a/examplePreview";
        status.message = "Sign in to Tailscale in your browser";
      }
      return structuredClone({ enrollment_id, connection_id: draft.connection.connection_id, status, error: null } satisfies VpnEnrollmentSnapshot);
    }
    case "save_vpn_enrollment": {
      const { enrollment_id, name } = request<{ enrollment_id: string; name: string }>(payload);
      const draft = vpn_enrollments.get(enrollment_id);
      if (!draft) throw new Error("This sign-in was canceled.");
      const status = vpn_snapshot.connections.find((item) => item.connection_id === draft.connection.connection_id);
      if (status?.state !== "connected") throw new Error("Finish signing in before saving this connection.");
      if (!draft.adopted) {
        vpn_connections = { revision: `preview-vpn-${++revision}`, connections: [...vpn_connections.connections, { ...draft.connection, name }] };
        draft.adopted = true;
        return structuredClone({ ...vpn_connections, snapshot: vpn_snapshot });
      }
      return structuredClone(vpn_connections);
    }
    case "cancel_vpn_enrollment": {
      const { enrollment_id } = request<{ enrollment_id: string }>(payload);
      const draft = vpn_enrollments.get(enrollment_id);
      if (draft && !draft.adopted) {
        vpn_snapshot.connections = vpn_snapshot.connections.filter((item) => item.connection_id !== draft.connection.connection_id);
        vpn_enrollments.delete(enrollment_id);
      }
      return;
    }
    case "save_vpn_connection": {
      const { connection: input } = request<{ connection: VpnSaveInput }>(payload);
      const connection = { ...input, connection_id: input.connection_id ?? crypto.randomUUID() };
      const summary = previewVpnSummary(connection, vpn_connections.connections);
      vpn_connections = {
        revision: `preview-vpn-${++revision}`,
        connections: input.connection_id === null
          ? [...vpn_connections.connections, summary]
          : vpn_connections.connections.map((item) => item.connection_id === connection.connection_id ? summary : item),
      };
      return structuredClone(vpn_connections);
    }
    case "delete_vpn_connection": {
      const { connection_id } = request<{ connection_id: string }>(payload);
      vpn_connections = {
        revision: `preview-vpn-${++revision}`,
        connections: vpn_connections.connections.filter((item) => item.connection_id !== connection_id),
      };
      return structuredClone(vpn_connections);
    }
    case "connect_vpn": {
      const { connection_id } = request<{ connection_id: string }>(payload);
      const connection = vpn_connections.connections.find((item) => item.connection_id === connection_id);
      if (!connection) throw new Error("This sample VPN connection no longer exists.");
      if (!vpn_snapshot.supports_multiple && vpn_snapshot.connections.length > 0) throw new Error("Update ctld to connect multiple VPNs.");
      const joined = vpn_monitor.interest(vpn_snapshot.connections.find((item) => item.connection_id === connection_id), true);
      if (joined) return joined;
      const tailscale = connection.provider === "tailscale";
      const connected = !tailscale || signed_in_tailnets.has(connection_id);
      const status: VpnStatus = {
        provider: connection.provider ?? "openconnect",
        vpn_id: connection_id, state: connected ? "connected" : "starting", running: connected, connection_id,
        ...(vpn_param === "release" && { shared_container: true, locally_connected: true }),
        ...(tailscale && { hostname: connection.hostname, auth_url: connected ? null : "https://login.tailscale.com/a/examplePreview" }),
        ...(tailscale && connected && tailnet_account),
        ...("url" in connection && { vpn_url: connection.url, username: connection.username }),
        endpoint: connected ? `socks5h://127.0.0.1:${next_vpn_port++}` : null, container_name: `preview-${connection_id}`,
      };
      vpn_snapshot.connections = [...vpn_snapshot.connections.filter((item) => item.vpn_id !== connection_id), status];
      return structuredClone(status);
    }
    case "open_vpn_sign_in": {
      const { vpn_id } = request<{ vpn_id: string }>(payload);
      if (enrollment_param === "browser-error") throw new Error("Could not open the browser for VPN sign-in.");
      if (enrollment_param === "waiting") return;
      signed_in_tailnets.add(vpn_id);
      vpn_snapshot.connections = vpn_snapshot.connections.map((status) => status.vpn_id === vpn_id ? {
        ...status, state: "connected", running: true, auth_url: null, message: null,
        ...tailnet_account, endpoint: `socks5h://127.0.0.1:${next_vpn_port++}`,
      } : status);
      return;
    }
    case "vpn_status":
      return vpn_monitor.status();
    case "stop_vpn": {
      const { vpn_id } = request<{ vpn_id: string }>(payload);
      const shared = vpn_monitor.interest(vpn_snapshot.connections.find((item) => item.vpn_id === vpn_id), false);
      if (shared) return shared;
      vpn_snapshot.connections = vpn_snapshot.connections.filter((item) => item.vpn_id !== vpn_id);
      return { ...stopped_vpn, vpn_id };
    }
    case "update_hosts":
      hosts = { revision: `preview-hosts-${++revision}`, document: request<{ document: HostCatalogDocument }>(payload).document };
      return structuredClone(hosts);
    case "load_keybindings":
      return { path: "Sample workspace", revision: "1", document: keybindings };
    case "save_keybindings":
      keybindings = request<{ document: KeybindingsDocument }>(payload).document;
      return { path: "Sample workspace", revision: String(++revision), document: keybindings };
    case "sync_command_menu":
      return { rejected: [] };
    case "acknowledge_attachment_event":
    case "cancel_attachment_open":
    case "acknowledge_task_log":
    case "cancel_task_logs":
    case "forget_ssh_credentials":
    case "cancel_ssh_probe":
    case "respond_ssh_prompt":
      return;
    case "plugin:window|set_title":
      document.title = `${(payload as { value: string }).value} · Sample workspace preview`;
      return;
    case "session_cache":
      return request<{ action: { kind: string } }>(payload).action.kind === "load"
        ? { kind: "loaded", cache: null }
        : { kind: "archived" };
    case "session_view": {
      const { target, action } = request<{ target: ConnectionTarget; action: ViewAction }>(payload);
      return target.kind === "local" && action.kind === "get" && action.session_id === split_view?.session_id
        ? split_view : null;
    }
    case "list_ssh_config_hosts":
      return { hosts: structuredClone(ssh_config_hosts), warnings: [] };
    case "list_ssh_identity_files":
      return { identity_files: [{ path: "/sample/.ssh/id_ed25519", display_path: "~/.ssh/id_ed25519" }], warnings: [] };
    case "probe_ssh_host": {
      const { target } = request<{ target: ConnectionTarget }>(payload);
      connectedHosts.add(connectionKey(target));
      pausedHosts.delete(connectionKey(target));
      const configured = previewTargets.find((known) => sameTarget(known, target));
      return configured?.kind === "ssh" ? configured.remote_info : {
        remote_id: `sample-${target.kind === "ssh" ? target.destination : "local"}`, agent_version: "0.1.0",
      };
    }
    case "ssh_connection_status": {
      const { target } = request<{ target: ConnectionTarget }>(payload);
      return { connected: connectedHosts.has(connectionKey(target)), manually_disconnected: pausedHosts.has(connectionKey(target)) };
    }
    case "disconnect_ssh_host": {
      const { targets } = request<{ targets: ConnectionTarget[] }>(payload);
      for (const target of targets) {
        connectedHosts.delete(connectionKey(target));
        pausedHosts.add(connectionKey(target));
      }
      return;
    }
    case "list_sessions": {
      const { target } = request<{ target: ConnectionTarget }>(payload);
      const matching = sessions.filter((session) => sameTarget(session.target, target));
      return { sessions: matching, shell_states: Object.fromEntries(matching.map((session) => [session.session_id, previewShell(session)])) };
    }
    case "inspect_known_sessions": {
      const { session_ids } = request<{ session_ids: string[] }>(payload);
      return session_ids.map((session_id) => {
        const session = sessions.find((item) => item.session_id === session_id) ?? null;
        return { session_id, session, shell_state: session ? previewShell(session) : null, error: null };
      });
    }
    case "create_session": {
      const { target, terminal_size } = request<CreateSessionRequest>(payload);
      const session: SessionSummary = {
        target, terminal_size, session_id: `sample-shell-${++revision}`, name: "zsh",
        status: "running", next_sequence: "0", last_seen_at_ms: Date.now(),
      };
      sessions.push(session);
      return session;
    }
    case "rename_session": {
      const { target, session_id, name } = request<RenameSessionRequest>(payload);
      const host_key = targetKey(target);
      const host_sessions = sessions.filter((session) => targetKey(session.target) === host_key);
      const session = host_sessions.find((candidate) => candidate.session_id === session_id);
      if (!session) throw { code: "session_not_found", message: "No sample session matches that ID on this host." };
      if (!name.length || name.length > 64) throw {
        code: "invalid_session_name", message: "Session names must contain between 1 and 64 bytes.",
      };
      if (/[^A-Za-z0-9_.-]/.test(name)) throw {
        code: "invalid_session_name", message: "Session names may contain only ASCII letters, digits, '-', '_', and '.'.",
      };
      if (host_sessions.some((candidate) => candidate.session_id !== session_id && candidate.name === name)) throw {
        code: "session_already_exists", message: `A session named ${name} already exists on this host.`,
      };
      session.name = name;
      for (const { session: attached } of attachments.values()) {
        if (attached.session_id === session_id && targetKey(attached.target) === host_key) attached.name = name;
      }
      if (host_key === "local" && split_view?.session_id === session_id && split_view.session_name !== name) {
        split_view = { ...split_view, session_name: name, revision: String(++revision) };
      }
      return structuredClone(session);
    }
    case "kill_session": {
      const { session_id } = request<{ session_id: string }>(payload);
      sessions = sessions.filter((session) => session.session_id !== session_id);
      return;
    }
    case "open_attachment": {
      const data = request<OpenAttachmentRequest>(payload);
      const view = data.target.kind === "local" ? split_view : null;
      const pane = view?.session_id === data.session ? view.terminals[0]
        : view?.terminals.find(({ terminal_id }) => terminal_id === data.session);
      const session = view && pane
        ? { ...requireSession(view.session_id), ...pane, view_id: view.view_id }
        : requireSession(data.session);
      const terminal_size = pane?.terminal_size ?? data.terminal_size;
      const attachment_id = `sample-attachment-${++revision}`;
      const on_event = channel<AttachmentEvent>(payload, "on_event");
      channel<string>(payload, "on_opening").onmessage(attachment_id);
      attachments.set(attachment_id, { channel: on_event, sequence: Number(data.resume_from ?? 0), session,
        owns_layout: data.request_layout_lease,
        uploaded_bytes: 0, downloaded_bytes: 0 });
      if (data.resume_from === null) {
        if (view && pane) emitSplitCheckpoint(on_event, attachment_id, session, terminal_size, pane !== view.terminals[0]);
        else emitOutput(attachment_id, previewOutput(session));
      }
      return {
        attachment_id,
        session: { ...session, terminal_size },
        replay_from: data.resume_from ?? "0",
        history_gap: false,
        terminal_size_mismatch: false,
        input_lease: { held: true, owned_by_client: true },
        layout_lease: { held: data.request_layout_lease, owned_by_client: data.request_layout_lease },
        shell_state: previewShell(session),
      };
    }
    case "detach_attachment":
      attachments.delete(request<AttachmentIdRequest>(payload).attachment_id);
      return;
    case "send_input": {
      const data = request<AttachmentInputRequest>(payload);
      const input = atob(data.data_base64);
      const attachment = attachments.get(data.attachment_id);
      if (attachment) attachment.uploaded_bytes += input.length + 64;
      // Deliberately a terminal echo, never command execution.
      emitOutput(data.attachment_id, input.replace(/\r/g, "\r\n\x1b[90mPreview input only · no command executed\x1b[0m\r\n\x1b[32m❯\x1b[0m "));
      return;
    }
    case "resize_attachment": {
      const data = request<AttachmentResizeRequest>(payload);
      const attachment = attachments.get(data.attachment_id);
      attachment?.channel.onmessage({ event_type: "pty_geometry_changed", attachment_id: data.attachment_id, event_id: `geometry-${++revision}`, terminal_size: data.terminal_size, observed_sequence: String(attachment.sequence) });
      return;
    }
    case "resize_attachment_divider": {
      const data = request<AttachmentDividerResizeRequest>(payload);
      const owner = attachments.get(data.attachment_id);
      if (!split_view || !owner?.owns_layout || owner.session.view_id !== split_view.view_id) {
        throw new Error("Take resize control to resize the sample split.");
      }
      if (data.view_id !== split_view.view_id || data.expected_revision !== split_view.revision ||
        data.split_path.length || data.boundary !== 0 || split_view.layout.kind !== "split" || split_view.zoomed_terminal_id) {
        throw new Error("The sample divider is unavailable.");
      }
      const available = split_view.canvas_size.columns - 1;
      const left = Math.max(1, Math.min(data.position, available - 1));
      const right = available - left;
      const panes = [
        { ...split_view.panes[0], columns: left },
        { ...split_view.panes[1], left: left + 1, columns: right },
      ];
      publishSplitView({ ...split_view, panes, layout: { ...split_view.layout, weights: [left, right] } }, data);
      return;
    }
    case "set_attachment_view_zoom": {
      const { attachment_id, terminal_id } = request<AttachmentViewZoomRequest>(payload);
      const owner = attachments.get(attachment_id);
      if (!split_view || !owner?.owns_layout || owner.session.view_id !== split_view.view_id) {
        throw new Error("Take resize control to zoom the sample split.");
      }
      if (terminal_id !== null && !split_view.panes.some((pane) => pane.terminal_id === terminal_id)) {
        throw new Error("The sample pane no longer exists.");
      }
      publishSplitView({ ...split_view, zoomed_terminal_id: terminal_id });
      return;
    }
    case "acquire_attachment_lease":
    case "release_attachment_lease": {
      const data = request<AttachmentLeaseRequest>(payload);
      const owned = command === "acquire_attachment_lease";
      const attachment = attachments.get(data.attachment_id);
      if (attachment && data.lease === "layout") attachment.owns_layout = owned;
      attachment?.channel.onmessage({ event_type: "lease_status", attachment_id: data.attachment_id, lease: data.lease, status: { held: owned, owned_by_client: owned } });
      return;
    }
    case "load_task_definitions":
      return { scope: request<{ scope: TaskDefinitionScope }>(payload).scope, path: "Sample definitions", definitions: structuredClone(definitions) };
    case "save_task_definition": {
      const data = request<{ definition_id: string; definition: TaskDefinition }>(payload);
      const saved: SavedTaskDefinition = { ...data, revision: String(++revision) };
      definitions = [...definitions.filter((item) => item.definition_id !== saved.definition_id), saved];
      return saved;
    }
    case "remove_task_definition":
      definitions = definitions.filter((item) => item.definition_id !== request<{ definition_id: string }>(payload).definition_id);
      return;
    case "task_request": {
      const data = request<TaskRequest>(payload);
      if (data.type === "list_tasks") return { type: "task_list", tasks: structuredClone(tasks) };
      if (data.type === "register_task") {
        const task = { task_id: data.task_id, definition: data.definition, desired_state: "stopped" as const, active_run: null, last_run: null };
        tasks.push(task);
        return { type: "task_created", task };
      }
      const task = tasks.find((item) => item.task_id === data.task);
      if (!task) throw new Error("Sample task not found. Reload to reset the preview.");
      if (data.type === "remove_task") {
        tasks = tasks.filter((item) => item.task_id !== data.task);
        return { type: "task_removed", task_id: data.task };
      }
      if (data.type === "update_task") task.definition = data.definition;
      if (data.type === "stop_task") {
        task.desired_state = "stopped";
        task.last_run = task.active_run ? { ...task.active_run, state: "stopped", ended_at_ms: 1790000009000, exit_code: 0 } : task.last_run;
        task.active_run = null;
      }
      if (data.type === "start_task" || data.type === "restart_task") {
        task.desired_state = "running";
        task.active_run = { run_id: `sample-run-${++revision}`, state: "running", started_at_ms: 1790000009000, ended_at_ms: null, exit_code: null, definition: task.definition };
      }
      return { type: "task_status", task: structuredClone(task) };
    }
    case "watch_task_logs": {
      const task = tasks.find((item) => item.task_id === request<{ task_id: string }>(payload).task_id);
      const subscription_id = `sample-logs-${++revision}`;
      const run = task?.active_run ?? task?.last_run;
      if (run) {
        const output = task?.task_id === "preview-task-0"
          ? "Sample workspace · browser preview\n\n> ctmux-app@0.1.0 dev\n> vite\n\n  VITE v7.0.4  ready in 184 ms\n\n  ➜  Local:   http://localhost:1430/\n  ➜  Network: use --host to expose\n\n  10:42:18 [vite] hmr update /src/App.css\n  10:42:20 [vite] hmr update /src/components/sessions/SessionSidebar.tsx\n"
          : "Sample workspace · browser preview\n\nAll checks passed.\nProcess exited with code 0.\n";
        channel<TaskLogEvent>(payload, "onEvent").onmessage({ event_type: "log", subscription_id, run_id: run.run_id, sequence: "1", stream: "stdout", data: Array.from(new TextEncoder().encode(output)) });
      }
      return subscription_id;
    }
    case "list_port_forwards": {
      const { target } = request<{ target: ConnectionTarget }>(payload);
      const host_id = target.kind === "ssh" ? target.host_id : "local";
      const ids = new Set(workspace.document.port_forwards?.filter((forward) => forward.host_id === host_id).map((forward) => forward.forward_id));
      return [...forwards.values()].filter((status) => ids.has(status.forward.forward_id));
    }
    case "configure_port_forward": {
      const { target, forward, enabled } = request<{ target: ConnectionTarget; forward: LocalPortForward; enabled: boolean }>(payload);
      const connected = connectedHosts.has(connectionKey(target));
      const status: PortForwardStatus = { forward, state: connected ? "active" : "waiting_for_authentication", message: connected ? null : "Connect this host to activate the forward." };
      if (enabled) forwards.set(forward.forward_id, status);
      else forwards.delete(forward.forward_id);
      return status;
    }
    case "list_remote_listeners":
      return {
        listeners: [
          ...[5432, 8080, 9090].map((port) => ({ bind_address: "127.0.0.1", port, protocol: "tcp" })),
          { bind_address: "127.0.0.1", port: 5353, protocol: "udp" },
        ],
        warnings: [],
      };
    case "check_local_port":
      return { port: request<{ port: number }>(payload).port, available: true, message: null };
    case "save_ssh_config_host": {
      const { alias } = request<{ alias: string }>(payload);
      if (!ssh_config_hosts.some((host) => host.destination === alias)) ssh_config_hosts.push({ destination: alias });
      return { destination: alias };
    }
    case "restart_local_daemon":
      return { terminated_sessions: sessions.filter((session) => session.target.kind === "local").length };
    case "restart_task_daemon":
      return;
    default:
      throw new Error(`The browser preview does not simulate ${command}.`);
  }
}, { shouldMockEvents: true });

// Fictional samples exercise the real status bar without opening a transport.
const statistics_timer = setInterval(() => {
  for (const [attachment_id, attachment] of attachments) {
    attachment.channel.onmessage({
      event_type: "attachment_statistics",
      attachment_id,
      uploaded_bytes: String(attachment.uploaded_bytes),
      downloaded_bytes: String(attachment.downloaded_bytes),
      round_trip_ms: attachment.session.target.kind === "ssh" ? 32.6 : 0.8,
      event_lag_ms: 0.6,
      pending_events: 0,
      history_session_id: attachment.session.session_id,
      history_retained_bytes: "1048576",
    });
  }
}, 500);
import.meta.hot?.dispose(() => clearInterval(statistics_timer));

// Dynamic import ensures the native window API sees mockWindows first.
const { default: App } = await import("../src/App");
createRoot(document.getElementById("root")!).render(<App />);
