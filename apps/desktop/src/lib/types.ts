import type { DisplayText } from "../features/i18n/messages";

export type Sequence = string;

export type ComponentUpdatePackage = "ctl_agent" | "full_bundle";
export type BundleChannel = "nightly" | "stable";
export interface DesktopBuildInfo {
  channel: BundleChannel | "local" | "dev" | "prerelease";
  version: string;
  source_revision: string | null;
  built_at: string;
}
export interface UpdaterBuildInfo {
  version: string;
  channel: string | null;
  source_revision: string | null;
}
export interface ComponentBuildInfo {
  version: string;
  source_revision: string | null;
  source_fingerprint: string;
  dirty: boolean;
}
export interface PublishedBundleCatalog {
  channel: BundleChannel;
  bundle_id: string;
  publication_id?: string | null;
  app_version: string;
  git_revision: string;
  targets: {
    target_triple: string;
    compatible: boolean;
    components: Record<string, { build: ComponentBuildInfo; protocols: ComponentProtocolVersion[] }>;
  }[];
}
export interface ComponentUpdateCatalog {
  default_channel: BundleChannel;
  local_development: boolean;
  catalog: PublishedBundleCatalog | null;
  error: string | null;
}
export type ComponentUpdateSource = { kind: "automatic" } | { kind: "published"; channel: BundleChannel } | { kind: "working_tree" } | { kind: "selected" } | {
  kind: "provided";
  path: string;
  local_build: boolean;
  ctld_package: string | null;
};
export interface ComponentUpdateOptions {
  package: ComponentUpdatePackage;
  source: ComponentUpdateSource;
}
export interface ComponentUpdateRequest {
  targets: ConnectionTarget[];
  attempt_id: string;
  options: ComponentUpdateOptions;
}
export type ComponentUpdateState = "updating" | "complete" | "failed" | "cancelled";
export interface ComponentUpdateProgress {
  host_index: number;
  state: ComponentUpdateState;
  progress: RemoteAgentInstallProgress | null;
}
export interface ComponentUpdateHostResult {
  host_index: number;
  state: ComponentUpdateState;
  result: {
    package: ComponentUpdatePackage;
    bundle_id: string;
    target_triple: string;
    services_preserved: boolean;
    remote_archive_reused?: boolean;
  } | null;
  error: string | null;
}
export interface ComponentUpdateContext {
  targets?: readonly ConnectionTarget[];
  package?: ComponentUpdatePackage;
  source?: ComponentUpdateSource;
}

export interface RuntimeTargetBuild {
  build: ComponentBuildInfo;
  channels: string[];
  current?: boolean;
}

export interface InstalledRuntimeTarget {
  target_triple: string;
  builds: InstalledRuntimeBuild[];
  /** Published channel heads that still have a verified local payload. */
  current_publications?: Record<string, string>;
}

export interface InstalledRuntimeBuild extends RuntimeTargetBuild {
  build_label?: string | null;
  bundle_id?: string;
}

export interface AboutRuntimeStatus {
  active: string | null;
  build_label: string | null;
  origin: { channel: string; publication_id?: string | null } | null;
  missing: boolean;
  /** One entry per complete native build identity, including its retained catalog memberships. */
  build_channels?: RuntimeTargetBuild[];
  target_triple?: string | null;
  active_build?: ComponentBuildInfo | null;
  /** Complete runtime builds retained on this computer, including other architectures. */
  installed_targets?: InstalledRuntimeTarget[];
}

export interface AboutRuntimeSyncResult {
  state: "installed" | "pinned" | "current";
}

export interface CredentialTarget {
  name: string;
  target: SshConnectionTarget;
}

export interface CredentialRecord {
  credential_id: string;
  name: string;
  kind: "ssh_password" | "ssh_key_passphrase" | "ssh_credential" | "vpn_password" | "tailscale_sign_in" | "openvpn_profile";
  storage: "keychain" | "vpn_settings" | "vpn_host";
  target: string | null;
  account: string | null;
  created_at_ms: number | null;
  updated_at_ms: number | null;
  detail: string | null;
  action: "forget" | "manage_vpn";
  vpn_connection_id: string | null;
}

export interface CredentialSourceStatus {
  source: "keychain" | "vpn";
  state: "ready" | "partial" | "unavailable" | "unsupported";
  message: string | null;
}

export interface CredentialsSnapshot {
  metadata_import_required: boolean;
  credentials: CredentialRecord[];
  sources: CredentialSourceStatus[];
  checked_at_ms: number;
}

export interface IdentityFile {
  identity_id: string;
  path: string;
  display_path: string;
  file_version: string | null;
  key_type: string | null;
  fingerprint: string | null;
  encrypted: boolean | null;
  file_state: "ready" | "missing" | "unreadable" | "unsupported";
  passphrase_state: "saved" | "not_saved" | "not_required" | "file_changed" | "unknown";
  detail: string | null;
  used_by: string[];
}

export interface IdentitySnapshot {
  metadata_import_required: boolean;
  keychain_message: string | null;
  identity_files: IdentityFile[];
  complete: boolean;
  warning: string | null;
  keychain_available: boolean;
  checked_at_ms: number;
}

export interface SaveIdentityPassphraseRequest {
  path: string;
  file_version: string;
  passphrase: string;
}

export interface ComponentProtocolVersion {
  name: string;
  build: number;
  version: string;
  supported_versions: string[];
}

export interface ComponentVersionInfo {
  version: string | null;
  source_revision: string | null;
  source_fingerprint: string | null;
  dirty: boolean | null;
  protocols: ComponentProtocolVersion[];
}

export type ComponentVersionStatus = "current" | "outdated" | "newer" | "different_build" | "incompatible" | "unknown" | "not_running" | "unavailable";
export type ComponentActionKind = "restart" | "reconnect";

export interface ComponentVersionRow {
  component_id: string;
  component: "ctmux" | "ctld" | "ctmuxd" | "ctl-taskd" | "ctl_agent";
  label: string;
  location: "local" | "remote";
  host_id: string | null;
  /** Stable host grouping, including authenticated accounts without a saved host. */
  host_key?: string | null;
  host_name?: string | null;
  /** Bundle target reported by an inspected or attached agent. */
  observed_agent_target?: string | null;
  observation: "running" | "bundled" | "last_observed" | "installed" | "not_checked" | "legacy";
  status: ComponentVersionStatus;
  running: ComponentVersionInfo | null;
  available: ComponentVersionInfo | null;
  installed?: ComponentVersionInfo | null;
  restart_required?: boolean;
  legacy_protocols?: { name: string; version: number }[];
  /** Protocols compiled into the app; the available executable may itself be stale. */
  required_protocols?: ComponentProtocolVersion[];
  restart_supported: boolean;
  action: ComponentActionKind | null;
  detail: string | null;
  error: string | null;
  error_code?: string | null;
  /** Existing SSH master or active terminal transport observed during this check. */
  connected?: boolean | null;
}

export interface ComponentVersionsSnapshot {
  components: ComponentVersionRow[];
}

export interface ComponentActionPreflight {
  action_token: string;
  component_id: string;
  component: ComponentVersionRow["component"];
  location: ComponentVersionRow["location"];
  host_id: string | null;
  label: string;
  action: ComponentActionKind;
  running: ComponentVersionInfo | null;
  available: ComponentVersionInfo | null;
  impact: {
    ssh_connections: number | null;
    port_forwards: number | null;
    vpn_connections: number | null;
    terminal_sessions: number | null;
    kind?: "local_terminal" | "local_tasks" | "local_broker" | "remote_terminal" | "remote_saved_terminal" | "remote_reconnect" | null;
    active_transports?: number | null;
    description: string;
  };
}

export interface ComponentActionResult {
  component_id: string;
  component: ComponentVersionRow["component"];
  location: ComponentVersionRow["location"];
  host_id: string | null;
  action: ComponentActionKind;
  running: ComponentVersionInfo | null;
  detail: string | null;
  summary?:
    | { kind: "local_terminal_restart" | "remote_terminal_restart"; ended_sessions: number }
    | { kind: "remote_reconnect"; verified_transports: number }
    | null;
}

export interface ComponentSessionsReset {
  scope: "local" | "remote";
  remote_id?: string | null;
  host_ids: string[];
  session_ids: string[];
  attachment_ids: string[];
}

export interface ComponentReconnectRequest {
  action_id: string;
  attachment_ids: string[];
}

export interface ComponentReconnectResult {
  attachment_id: string;
  replacement_attachment_id: string | null;
  error: string | null;
}

export interface CommandKeybinding {
  code: string;
  primary: boolean;
  shift?: boolean;
  alt?: boolean;
}

export interface KeybindingOverride {
  command_id: string;
  /** null explicitly removes a default binding. */
  keybinding: CommandKeybinding | null;
}

export interface TerminalPrefixSettings {
  key: string | null;
  bindings: { command_id: string; key: string | null }[];
}

export interface KeybindingsDocument {
  schema_version: 1;
  overrides: KeybindingOverride[];
  prefix?: TerminalPrefixSettings;
}

export interface KeybindingsSnapshot {
  path: string;
  /** Exact source text for compare-and-swap with external editor changes. */
  revision: string | null;
  document: KeybindingsDocument;
}

export interface NativeCommandBinding {
  command_id: string;
  title: string;
  keybinding: CommandKeybinding | null;
  enabled: boolean;
}

export interface RejectedNativeCommand {
  command_id: string | null;
  index: number;
  message: string;
}

export interface NativeCommandMenuResult {
  rejected: RejectedNativeCommand[];
}

export interface RemoteIdentity {
  remote_id: string;
  agent_version: string;
  ctmux_restart_supported?: boolean;
  bundle?: RemoteAgentInstallResult;
}

export type SshRemotePlatform = "unix" | "windows";

export interface SshConnectionTarget {
  /** Runtime-only: retained workspace references cannot currently be connected. */
  unavailable?: string;
  /** Verified remote environment and last observed installed version. */
  remote_info?: RemoteIdentity;
  kind: "ssh";
  /** App-owned identity; stripped at the native transport boundary. */
  host_id?: string;
  /** Display-only host identity and selected connection method. */
  host_name?: string;
  method_id?: string;
  /** Runtime provider binding; persisted on the connection method. */
  tailscale_node_id?: string;
  /** SSH-config origin, retained even when using a private master. */
  ssh_config_alias?: string;
  /** Runtime copy of the method's master preference; absent uses its source default. */
  use_ssh_config_master?: boolean;
  /** Remote OpenSSH shell convention. Defaults to Unix. */
  remote_platform?: SshRemotePlatform;
  destination: string;
  hostname?: string;
  user?: string;
  port?: number;
  identity_file?: string;
  /** Saved VPN profile, resolved to its current proxy before connecting. */
  vpn_connection_id?: string;
  /** Persisted route references, resolved from saved gateways and host methods. */
  gateway_route?: SshGatewayRouteStep[];
  /** Runtime-only gateway definitions passed to the native SSH boundary. */
  gateways?: ResolvedSshGateway[];
}

export type SshGatewayMode =
  | "automatic"
  | "native_only"
  | "agent_relay_only";

export interface SshGatewayReference {
  gateway_id: string;
  mode: SshGatewayMode;
}

export interface VpnGatewayReference {
  vpn_connection_id: string;
}

export interface HostGatewayReference {
  host_id: string;
  method_id: string;
  mode: SshGatewayMode;
}

export type SshGatewayRouteStep = SshGatewayReference | VpnGatewayReference | HostGatewayReference;

export interface WorkspaceSshGateway {
  kind?: "ssh" | "socks5";
  gateway_id: string;
  name: string;
  destination: string;
  hostname?: string;
  user?: string;
  port?: number;
  identity_file?: string;
  remote_info?: RemoteIdentity;
}

export interface ResolvedSshGatewayReference extends WorkspaceSshGateway {
  mode: SshGatewayMode;
}

export interface ResolvedVpnGateway {
  kind: "vpn";
  gateway_id: string;
  name: string;
  destination: string;
  vpn_connection_id: string;
  mode: "automatic";
  hostname?: never;
  user?: never;
  port?: never;
  identity_file?: never;
  remote_info?: never;
}

export type ResolvedSshGateway = ResolvedSshGatewayReference | ResolvedVpnGateway;

export interface LocalWslTarget {
  kind: "local_wsl";
  /** Stable workspace identity for the Windows default distribution. */
  host_id: "local-wsl";
  /** Only explicit helper actions pin the observed Linux account. */
  remote_info?: RemoteIdentity;
}

export type VpnOwnerTarget = LocalWslTarget | SshConnectionTarget;
export type PortForwardTarget = LocalWslTarget | SshConnectionTarget;
export type ConnectionTarget = { kind: "local" } | PortForwardTarget;

/** Live broker observation; never persisted in the host catalog. */
export interface SshConnectionStatus {
  connected: boolean;
  manually_disconnected: boolean;
}

/** A bounded SSH greeting check that never authenticates or starts a route. */
export interface SshReachability {
  state: "available" | "unavailable" | "not_checked" | "unknown";
  reason: "vpn_disconnected" | "route_requires_connection" | "unsupported_configuration" |
    "connection_refused" | "timed_out" | "invalid_greeting" | "check_failed" | null;
  message: string | null;
}

export interface HostReachabilityObservation {
  state: SshReachability["state"] | "checking";
  reason: SshReachability["reason"];
  /** Methods whose endpoint answered with an SSH greeting; these are not authenticated connections. */
  method_names: string[];
  message: DisplayText | null;
  checked_at_ms: number | null;
}

export interface HostConnectionStatus {
  state: "checking" | "connected" | "connecting" | "disconnecting" | "disconnected" | "error";
  method_names: DisplayText[];
  message: DisplayText | null;
  /** Manual pause policy is independent of observed SSH-master availability. */
  manually_disconnected?: boolean;
  /** Runtime SSH-master evidence; this does not establish terminal/network health. */
  observation?: HostConnectionObservation;
  /** Independent endpoint reachability; never grants connection or attachment authority. */
  reachability?: HostReachabilityObservation;
  /** An attempt is independent of already observed SSH-master availability. */
  operation?: HostConnectionOperation;
}

export interface HostConnectionObservation {
  availability: "available" | "unavailable" | "unknown";
  completeness: "complete" | "partial" | "failed" | "pending";
  method_names: DisplayText[];
  failed_method_names: DisplayText[];
  message: DisplayText | null;
  checked_at_ms: number | null;
  /** A route/configuration change invalidated the previous observation. */
  stale: boolean;
}

export interface HostConnectionOperation {
  kind: "connect" | "disconnect" | null;
  state: "idle" | "pending" | "failed";
  method_name: string | null;
  message: DisplayText | null;
}

export type HostConnectionChange = (
  target: ConnectionTarget,
  state: "connecting" | "connected" | "error" | "cancelled",
  message?: DisplayText,
) => void;

export interface WorkspaceHost {
  /** Runtime provenance; omitted on persisted records and legacy callers. */
  source?: "saved" | "ssh_config" | "tailscale" | "unavailable";
  /** Runtime discovery metadata, never a saved host definition. */
  tailscale_device?: TailscaleDevice;
  /** Runtime workspace observation, separate from the saved catalog identity. */
  expected_remote_info?: RemoteIdentity;
  host_id: string;
  name: string;
  connection_methods: WorkspaceConnectionMethod[];
  preferred_method_id: string | null;
  remote_info?: RemoteIdentity;
}

export interface WorkspaceConnectionMethod {
  method_id: string;
  name: string;
  target: SshConnectionTarget;
  tailscale_node_id?: string;
  ssh_config_alias?: string;
  /** Absent uses SSH-config sharing for aliases and a private master otherwise. */
  use_ssh_config_master?: boolean;
}

export interface LegacyWorkspaceHost {
  host_id: string;
  target: ConnectionTarget;
}

export interface SessionReference {
  host_id: string;
  session_id: string;
}

/** A fresh attachment request, never a stored connection or lease. */
export interface AttachedTab extends SessionReference {
  resize_with_window: boolean;
}

/** Remembered presentation metadata, never authoritative runtime state. */
export interface WorkspaceSession extends SessionReference {
  name: string;
  last_known_cwd: string | null;
  last_known_cwd_display: string | null;
  last_known_terminal_size?: TerminalSize | null;
  last_seen_at_ms?: number | null;
}

export interface WorkspaceDocument {
  schema_version: 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10;
  workspace_id: string;
  /** Legacy definitions, migrated to hosts.json in schema 8. */
  hosts?: (WorkspaceHost | LegacyWorkspaceHost)[];
  host_identities?: WorkspaceHostIdentity[];
  sessions: WorkspaceSession[];
  tabs: WorkspaceTab[];
  pinned_tabs?: WorkspaceTab[];
  attached_tabs?: AttachedTab[];
  active_tab: WorkspaceTab | null;
  task_definitions?: SavedTaskDefinition[];
  task_drafts?: TaskDefinitionDraft[];
  task_definition_scope?: TaskDefinitionScope;
  sidebar_view?: WorkspaceSidebarView;
  task_references?: TaskReference[];
  port_forwards?: WorkspacePortForward[];
  ssh_gateways?: WorkspaceSshGateway[];
}

export interface LegacyWorkspaceDocument extends WorkspaceDocument {
  schema_version: 1 | 2 | 3 | 4 | 5 | 6 | 7;
  hosts: (WorkspaceHost | LegacyWorkspaceHost)[];
}

export interface WorkspaceHostIdentity {
  host_id: string;
  remote_info: RemoteIdentity;
}

export interface HostCatalogDocument {
  schema_version: 1 | 2;
  hosts: WorkspaceHost[];
  ssh_gateways: WorkspaceSshGateway[];
  /** Schema 2 appearance overrides, including local and discovered identities. */
  host_colors?: Record<string, string>;
}

export interface HostCatalogSnapshot {
  revision: string | null;
  document: HostCatalogDocument;
}

export type WorkspaceSidebarView = "sessions" | "tasks" | "ports" | "vpn";

export type VpnProvider = "openconnect" | "tailscale" | "openvpn";

/** Saved connection metadata. Passwords and OpenVPN configurations are omitted. */
export type VpnConnection = OpenconnectVpnConnection | TailscaleVpnConnection | OpenvpnVpnConnection;

export interface OpenconnectVpnConnection {
  /** Missing on legacy OpenConnect profiles. */
  provider?: "openconnect";
  connection_id: string;
  name: string;
  url: string;
  username: string;
  has_password: boolean;
  auth_method: string | null;
  target_ip: string | null;
}

export interface TailscaleVpnConnection {
  provider: "tailscale";
  connection_id: string;
  name: string;
  hostname: string | null;
  accept_routes: boolean;
}

export type OpenvpnCredentials = "required" | "inline" | "optional";

export interface OpenvpnVpnConnection {
  provider: "openvpn";
  connection_id: string;
  name: string;
  has_credentials: boolean;
  credential_mode: OpenvpnCredentials | null;
}

export type VpnConnectionInput = OpenconnectVpnConnectionInput | TailscaleVpnConnection | OpenvpnVpnConnectionInput;

/** Only native storage may assign the ID of a new offline profile. */
export type VpnSaveInput = VpnConnectionInput |
  ((Omit<OpenconnectVpnConnectionInput, "connection_id"> | Omit<OpenvpnVpnConnectionInput, "connection_id">)
    & { connection_id: null });

export interface OpenvpnVpnConnectionInput {
  provider: "openvpn";
  connection_id: string;
  name: string;
  /** Null preserves the imported configuration when editing a connection. */
  config: string | null;
  replace_credentials: boolean;
  username: string | null;
  password: string | null;
}

export interface OpenconnectVpnConnectionInput {
  provider?: "openconnect";
  connection_id: string;
  name: string;
  url: string;
  username: string;
  /** Null preserves the stored password when editing a connection. */
  password: string | null;
  auth_method: string | null;
  target_ip: string | null;
}

export interface VpnEnrollmentInput {
  name: string;
  hostname: string | null;
  accept_routes: boolean;
}

export interface VpnEnrollmentSnapshot {
  enrollment_id: string;
  connection_id: string;
  status: VpnStatus;
  error: { code: string; message: string } | null;
}

export interface VpnConnectionsSnapshot {
  revision: string | null;
  connections: VpnConnection[];
}

export interface VpnEnrollmentSaveResult extends VpnConnectionsSnapshot {
  /** Native inventory verified on first save. A repeat save only returns profiles. */
  snapshot?: VpnSnapshot;
}

export type VpnState = "stopped" | "starting" | "connected" | "stopping";

export interface VpnStatus {
  provider?: VpnProvider;
  auth_url?: string | null;
  hostname?: string | null;
  tailnet?: string | null;
  message?: string | null;
  vpn_id?: string | null;
  state: VpnState;
  running: boolean;
  connection_id: string | null;
  /** Older ctld versions may omit connection metadata. */
  vpn_url?: string | null;
  username?: string | null;
  /** Local SOCKS5 proxy, distinct from the VPN server. */
  endpoint: string | null;
  container_name: string | null;
  container_id?: string | null;
  shared_container?: boolean;
  /** Omitted by older daemons; false means this daemon has no heartbeat interest. */
  locally_connected?: boolean | null;
  /** Metadata is retained because the current container state could not be observed. */
  status_unavailable?: boolean;
}

export interface VpnSnapshot {
  /** Desktop only. Identity returned by this gateway status check. */
  remote_info?: RemoteIdentity;
  /** Desktop only. A verified gateway can start its daemon on explicit Connect. */
  remote_daemon_stopped?: boolean;
  /** Missing on older daemons, which support only OpenConnect. */
  supported_providers?: VpnProvider[];
  supports_tailscale_enrollment?: boolean;
  connections: VpnStatus[];
  supports_multiple: boolean;
  discovery_warnings?: string[];
}

export interface VpnActionResult extends VpnStatus {
  /** Included by local owners that observed the inventory after this action. */
  snapshot?: VpnSnapshot;
}

export type PortForwardProtocol = "tcp" | "udp" | "any";

export interface LocalPortForward {
  forward_id: string;
  /** CLI listeners can bind the IPv6 loopback. The desktop editor creates IPv4 rules. */
  bind_address: "127.0.0.1" | "::1";
  local_port: number;
  remote_host: string;
  remote_port: number;
  /** Missing on legacy forwards, which use TCP. */
  protocol?: PortForwardProtocol;
}

export interface WorkspacePortForward extends LocalPortForward {
  host_id: string;
  name: string;
  enabled: boolean;
}

export type PortForwardState =
  | "waiting_for_authentication"
  | "active"
  | "error";

export interface PortForwardStatus {
  forward: LocalPortForward;
  state: PortForwardState;
  message: string | null;
  last_used_at_ms?: number;
}

export interface TcpListener {
  bind_address: string;
  port: number;
  /** Missing on older agents, which discover only TCP. */
  protocol?: "tcp" | "udp";
}

export interface TcpListenerCatalog {
  listeners: TcpListener[];
  warnings: string[];
  /** Older brokers only request TCP, so a missing UDP entry is inconclusive. */
  udp_supported?: boolean;
}

export interface LocalPortAvailability {
  port: number;
  available: boolean;
  message: string | null;
}

export interface WorkspaceSnapshot {
  isolated_config?: boolean;
  revision: string | null;
  document: WorkspaceDocument;
}

export interface SshConfigHost {
  destination: string;
}

export interface SshConfigHostCatalog {
  hosts: SshConfigHost[];
  warnings: string[];
}

export interface TailscaleDevice {
  /** Native node ID or a stable managed binding scoped to one local VPN. */
  node_id: string;
  vpn_connection_id?: string;
  vpn_name?: string;
  name: string;
  dns_name: string | null;
  addresses: string[];
  online: boolean | null;
  os: string | null;
}

export interface TailscaleDeviceCatalog {
  devices: TailscaleDevice[];
  warnings: string[];
  state: "available" | "not_installed" | "not_running" | "needs_login" | "error";
}

export interface SshIdentityFile {
  path: string;
  display_path: string;
}

export interface SshIdentityFileCatalog {
  identity_files: SshIdentityFile[];
  warnings: string[];
}

export interface SshHostDefinition {
  alias: string;
  hostname: string;
  user: string | null;
  port: number | null;
  identity_file: string | null;
}

export interface SaveSshConfigHostResponse {
  destination: string;
}

export type SshHostStorage = "ssh_config" | "local_storage";

export interface SshPrompt {
  prompt_id: string;
  kind:
    | "confirm"
    | "secret"
    | "credential_save"
    | "credential_save_error";
  message: string;
  warning?: string | null;
}

export interface RemoteCtmuxRestartResult {
  terminated_sessions: number;
}

export interface RemoteAgentInstallResult {
  app_version: string;
  bundle_id: string;
  git_revision: string;
  target_triple: string;
}

export interface RemoteAgentInstallProgress {
  ssh_upload_fallback?: boolean;
  phase:
    | "detecting_platform"
    | "preparing_bundle"
    | "downloading_bundle"
    | "building_bundle"
    | "checking_bundle"
    | "verifying_bundle"
    | "connecting"
    | "checking_remote_installation"
    | "checking_local_cache"
    | "using_local_cache"
    | "remote_download_updater"
    | "using_remote_updater"
    | "remote_install_runtime"
    | "upload_cached_updater"
    | "upload_cached_runtime"
    | "upload_fallback"
    | "transferring"
    | "extracting"
    | "checking"
    | "activating"
    | "reused"
    | "complete";
  file_name: string | null;
  transferred_bytes: number;
  total_bytes: number;
  bytes_per_second: number;
}

export interface TerminalSize {
  columns: number;
  rows: number;
  pixel_width: number | null;
  pixel_height: number | null;
}

export type InputDecision = "allow" | "decline" | "cancel";
type BorrowTimeout = { idle_ms: number } | { duration_ms: number };

export interface InputControl {
  revision: number;
  pending?: {
    request_id: number;
    request: { mode: "acquire" } | { mode: "borrow"; timeout: BorrowTimeout };
    requester: string;
    by_client: boolean;
    remaining_ms: number;
    /** Window-local monotonic deadline, retained across tab or pane switches. */
    deadline_ms?: number;
  };
  borrowed?: {
    timeout: BorrowTimeout;
    lent_by_client: boolean;
    remaining_ms: number;
  };
  outcome?: "busy" | "unavailable" | "stale" | "declined" | "owner_active" | "cancelled" | "reclaimed" | "timed_out";
}

export interface LeaseStatus {
  held: boolean;
  owned_by_client: boolean;
  input_control?: InputControl;
}

export type LeaseKind = "input" | "layout";
export type SessionStatus =
  | "running"
  | "exited"
  | "unknown"
  | "unreachable"
  | "missing";

export interface SessionSummary {
  // Missing on saved workspace entries until the daemon is inspected.
  view_id?: string;
  terminal_id?: string;
  target: ConnectionTarget;
  session_id: string;
  name: string;
  status: SessionStatus;
  terminal_size: TerminalSize;
  next_sequence: Sequence;
  last_seen_at_ms?: number | null;
  /** Internal provenance: restored fallback dimensions are never observed. */
  terminal_size_known?: boolean;
}

export type ShellType =
  | "bash"
  | "zsh"
  | "fish"
  | "pwsh"
  | "cmd"
  | "sh"
  | "unknown";

export type PromptPhase = "unknown" | "at_prompt" | "editing" | "running";
export type TuiHint = "unknown" | "inline" | "alternate_screen";

export type ProgramState = "idle" | "working" | "blocked" | "done" | "error";
export type BlockReason = "permission" | "question" | "auth";

export interface ProgramStatusRecord {
  id?: string;
  app?: string;
  state: ProgramState;
  kind?: BlockReason;
  progress?: number;
  title?: string;
  message?: string;
}

/** Daemon-owned OSC 7501 records, least recently updated first. */
export interface ProgramStatus {
  records: ProgramStatusRecord[];
  completion_count: number;
}

export interface ShellStateSummary {
  /** Missing on daemons without OSC 7501 support. */
  program_status?: ProgramStatus;
  shell_type: ShellType;
  cwd: string | null;
  cwd_display?: string | null;
  running_command: string | null;
  foreground_process_name?: string | null;
  prompt_phase: PromptPhase;
  tui_hint: TuiHint;
  revision: Sequence;
  observed_sequence: Sequence;
}

export interface FileLink {
  path: string;
  line: number | null;
  column: number | null;
  /** A Markdown heading fragment, decoded separately from the file path. */
  anchor?: string;
  /** A file URL naming a host can be inspected, but must never launch a local page. */
  source_only?: true;
}

export interface FilePreviewRequest extends FileLink {
  target: ConnectionTarget;
  cwd: string | null;
}

export type DownloadDestination = "downloads" | "choose_folder";

export interface DownloadProgress {
  bytes_written: number;
  total_bytes: number;
}

export type FileOperation =
  | { kind: "metadata"; path: string; cwd: string | null }
  | { kind: "read_file"; path: string; cwd: string | null; offset: number; length: number }
  | { kind: "list_directory"; path: string; cwd: string | null; offset: number; limit: number }
  | { kind: "git_status"; path: string; cwd: string | null };

export interface FileEntry {
  name: string;
  path: string;
  entry_type: "file" | "directory" | "other";
  size: number;
  is_symlink: boolean;
}

export interface GitFileEntry {
  path: string;
  original_path: string | null;
  index_status: string;
  worktree_status: string;
}

export type FileResponse =
  | { kind: "metadata"; path: string; entry: FileEntry | null }
  | { kind: "file"; path: string; data_base64: string; offset: number; total_size: number; eof: boolean }
  | { kind: "directory"; path: string; entries: FileEntry[]; next_offset: number | null }
  | { kind: "git_status"; path: string; entries: GitFileEntry[] }
  | { kind: "error"; code: string; message: string };

export interface FileRequest {
  request_id: string;
  target: ConnectionTarget;
  operation: FileOperation;
}

export interface PreviewSnapshot extends FileLink {
  target: ConnectionTarget;
  kind: "text" | "markdown" | "image";
  content: string;
  scroll_top: number;
  title: string;
  truncated: boolean;
}

/**
 * A session list plus best-effort non-attaching shell snapshots. Entries can
 * be absent when a session exits during refresh or cannot be inspected.
 */
export interface SessionListResponse {
  sessions: SessionSummary[];
  shell_states: Record<string, ShellStateSummary>;
}

export interface SessionInspection {
  session_id: string;
  session: SessionSummary | null;
  shell_state: ShellStateSummary | null;
  error: { code: string; message: string } | null;
}

export type WindowsShell = "cmd" | "powershell" | "pwsh" | "wsl" | "mingw";

export interface CreateSessionRequest {
  target: ConnectionTarget;
  working_directory: string | null;
  shell?: WindowsShell;
  terminal_size: TerminalSize;
}

export interface KillSessionRequest {
  target: ConnectionTarget;
  session_id: string;
}

export interface RenameSessionRequest {
  target: ConnectionTarget;
  session_id: string;
  name: string;
}

export interface RestartLocalDaemonResponse {
  terminated_sessions: number;
}

export type NotificationSeverity = "info" | "success" | "warning" | "error";

export interface NotificationAction {
  label: DisplayText;
  command_id: string;
  args?: { session_key?: string; target_key?: string; value?: string };
}

export interface NotificationInput {
  severity: NotificationSeverity;
  title: DisplayText;
  message: DisplayText;
  source: DisplayText;
  actions?: readonly NotificationAction[];
}

export interface AppNotification extends NotificationInput {
  id: string;
  source_key: string;
  created_at: number;
  updated_at: number;
  occurrence_count: number;
  read: boolean;
  toast_visible: boolean;
  resolved_at: number | null;
}

export interface OpenAttachmentRequest {
  history_rows?: number;
  target: ConnectionTarget;
  session: string;
  resume_from: Sequence | null;
  /** Cursor of the disk preview shown before opening the live pane. */
  cache_preview?: { terminal_id: string; sequence: Sequence };
  /** Native attachment handle retained after transport loss. */
  resume_attachment_id?: string;
  terminal_size: TerminalSize;
  request_input_lease: boolean;
  request_layout_lease: boolean;
}

export interface OpenAttachmentResponse {
  attachment_id: string;
  history_windows?: boolean;
  session: SessionSummary;
  replay_from: Sequence;
  history_gap: boolean;
  terminal_size_mismatch: boolean;
  input_lease: LeaseStatus;
  layout_lease: LeaseStatus;
  shell_state: ShellStateSummary;
}

export interface AttachmentIdRequest {
  attachment_id: string;
}

export type AttachmentDeliveryMode = "stream" | "state";
export type ActivityRegion = "header" | "cursor" | "footer";

export interface AttachmentDeliveryRequest extends AttachmentIdRequest {
  mode: AttachmentDeliveryMode;
  activity_region?: ActivityRegion;
}

export interface AttachmentInputRequest extends AttachmentIdRequest {
  data_base64: string;
  input_revision?: number;
  terminal_reply?: boolean;
}

export interface AttachmentInputDecisionRequest extends AttachmentIdRequest {
  request_id: number;
  decision: InputDecision;
}

export interface AttachmentResizeRequest extends AttachmentIdRequest {
  terminal_size: TerminalSize;
}

export type ResizeDirection = "left" | "right" | "up" | "down";

export interface DividerResize {
  view_id: string;
  expected_revision: string;
  split_path: number[];
  boundary: number;
  position: number;
}

export interface AttachmentDividerResizeRequest extends AttachmentIdRequest, DividerResize {
  request_id: string;
}

export interface AttachmentPaneResizeRequest extends AttachmentIdRequest {
  request_id: string;
  terminal_id: string;
  direction: ResizeDirection;
  amount: number;
}

export interface AttachmentViewZoomRequest extends AttachmentIdRequest {
  terminal_id: string | null;
}

export interface AttachmentLeaseRequest extends AttachmentIdRequest {
  lease: LeaseKind;
}

export interface AttachmentAckRequest extends AttachmentIdRequest {
  event_id: string;
}

export interface TerminalCheckpoint {
  format: string;
  format_version: number;
  sequence: Sequence;
  terminal_size: TerminalSize;
  payload_base64: string;
  input_prefix_base64: string;
}

export interface TerminalHistorySnapshot {
  format: string;
  format_version: number;
  sequence: Sequence;
  generation: string;
  revision: string;
  retained_bytes: string;
  truncated: boolean;
  lines: string[];
}

export interface TerminalHistoryRow {
  text: string;
  wrapped: boolean;
  styles?: TerminalHistoryStyleSpan[];
}

export type TerminalColor =
  | { kind: "indexed"; index: number }
  | { kind: "rgb"; red: number; green: number; blue: number };

export interface TerminalStyle {
  foreground?: TerminalColor;
  background?: TerminalColor;
  bold?: boolean;
  faint?: boolean;
  italic?: boolean;
  underline?: boolean;
  strikethrough?: boolean;
  blink?: boolean;
  inverse?: boolean;
}

export interface TerminalHistoryStyleSpan {
  start: number;
  length: number;
  style: TerminalStyle;
}

export interface TerminalHistoryManifest {
  snapshot_id: string;
  sequence: Sequence;
  generation: string;
  revision: string;
  total_rows: string;
  deferred_rows: string;
  total_bytes: string;
  total_lines: string;
  first_line: string;
  truncated: boolean;
  content_hash: string;
  scrollback_limit: string;
}

interface AttachmentEventBase {
  attachment_id: string;
}

export interface AttachmentStatisticsEvent extends AttachmentEventBase {
  event_type: "attachment_statistics";
  uploaded_bytes: string;
  downloaded_bytes: string;
  round_trip_ms: number | null;
  event_lag_ms: number | null;
  pending_events: number;
  history_session_id: string | null;
  history_retained_bytes: string | null;
}

interface PresentationEventBase extends AttachmentEventBase {
  event_id: string;
}

export interface ReplaceEvent extends PresentationEventBase {
  event_type: "replace";
  checkpoint: TerminalCheckpoint;
  history: TerminalHistorySnapshot;
  history_manifest?: TerminalHistoryManifest;
  history_gap: boolean;
}

export interface HistoryReadyEvent extends AttachmentEventBase {
  event_type: "history_ready";
  snapshot_id: string;
  rows: TerminalHistoryRow[];
  /** The preceding physical rows are held by this attachment for Find. */
  find_prefix?: { id: number; rows: number };
}

export type HistoryFindAction =
  | { kind: "search"; snapshot_id: string; term: string; case_sensitive: boolean; whole_word: boolean }
  | { kind: "page"; snapshot_id: string; first: number; count: number }
  | { kind: "release" };

export type HistoryFindResponse = { ranges: number[] } | { rows: TerminalHistoryRow[] } | null;

export interface AdvanceEvent extends PresentationEventBase {
  event_type: "advance";
  /** A repaint covers the entire range with fewer VT bytes. */
  kind: "raw" | "repaint";
  sequence_start: Sequence;
  sequence_end: Sequence;
  data_base64: string;
}

/** Native presentation progress. Only the foreground extension's sampled rows cross the bridge. */
export interface HiddenActivityEvent extends AttachmentEventBase {
  event_type: "hidden_activity";
  sequence_end: Sequence;
  region: ActivityRegion | null;
  /** A number reuses a row of the preceding sample in this batch. */
  lines: (string | number)[];
}

/** Replay a contiguous run already presented by the native model. */
export interface RendererCatchUpEvent extends Omit<AdvanceEvent, "event_type" | "kind"> {
  event_type: "renderer_catch_up";
}

export interface PtyGeometryChangedEvent extends PresentationEventBase {
  event_type: "pty_geometry_changed";
  terminal_size: TerminalSize;
  observed_sequence: Sequence;
}

export interface LeaseStatusEvent extends AttachmentEventBase {
  event_type: "lease_status";
  lease: LeaseKind;
  status: LeaseStatus;
  /** An unsolicited observation, not a reply to a local lease request. */
  notification?: boolean;
}

export type PaneResizeResultEvent = AttachmentEventBase & {
  event_type: "pane_resize_result";
  request_id: string;
} & ({ view: SessionView; error: null } | { view: null; error: { code: string; message: string } });

export interface ViewChangedEvent extends AttachmentEventBase {
  event_type: "view_changed";
  view: SessionView;
}

export interface ShellStateChangedEvent extends AttachmentEventBase {
  event_type: "shell_state_changed";
  shell_state: ShellStateSummary;
}

export interface SessionObservedEvent extends AttachmentEventBase {
  event_type: "session_observed";
  last_seen_at_ms: number;
}

export interface ServerErrorEvent extends AttachmentEventBase {
  event_type: "server_error";
  code: string;
  message: string;
}

export interface SessionEndedEvent extends AttachmentEventBase {
  event_type: "session_ended";
  session_id: string;
  exit_code: number | null;
}

export type AttachmentExitReason =
  | "detached"
  | "connection_closed"
  | "session_ended";

export interface AttachmentExitedEvent extends AttachmentEventBase {
  event_type: "attachment_exited";
  reason: AttachmentExitReason;
  exit_code: number | null;
  next_sequence: Sequence | null;
  received_sequence: Sequence;
}

export interface AttachmentErrorEvent extends AttachmentEventBase {
  event_type: "attachment_error";
  code: string;
  message: string;
}

export type AttachmentEvent =
  | AttachmentStatisticsEvent
  | ReplaceEvent
  | HistoryReadyEvent
  | AdvanceEvent
  | HiddenActivityEvent
  | RendererCatchUpEvent
  | PtyGeometryChangedEvent
  | LeaseStatusEvent
  | ViewChangedEvent
  | PaneResizeResultEvent
  | ShellStateChangedEvent
  | SessionObservedEvent
  | ServerErrorEvent
  | SessionEndedEvent
  | AttachmentExitedEvent
  | AttachmentErrorEvent;

export type ConnectionPhase =
  | "idle"
  | "connecting"
  | "attached"
  | "reconnecting"
  | "retry_wait"
  | "disconnected"
  | "ended"
  | "error";

export interface AttachmentViewState {
  phase: ConnectionPhase;
  /** Present only while a retry is scheduled; never persisted with the session. */
  retry_at_ms?: number | null;
  error_code: string | null;
  attachment_id: string | null;
  session: SessionSummary | null;
  input_lease: LeaseStatus;
  layout_lease: LeaseStatus;
  shell_state: ShellStateSummary | null;
  /** A checkpoint or output has been applied, including a checkpoint at sequence zero. */
  has_applied_content: boolean;
  reconnect_sequence: Sequence | null;
  /** Local feedback for an explicit input control request on this attachment. */
  input_lease_request?: { status: "pending"; acquire: boolean } | { status: "denied" };
  /** Retained history is being restored; this is not evidence of missing output. */
  history_loading: boolean;
  /** The retained scrollback could not be fully restored. */
  history_gap: boolean;
  /** Earlier lines fall outside the retained window. */
  history_limited?: boolean;
  terminal_size_mismatch: boolean;
  resize_with_window: boolean;
  /** Manual layout-control preference, independent of automatic canvas sizing. */
  resize_control_desired: boolean;
  message: DisplayText | null;
  /** Frontend-only ownership for feedback that belongs in input or layout controls. */
  message_kind?: "layout" | "input" | "input_rejected" | null;
}


export interface TaskDefinition {
  name: string;
  program: string;
  arguments: string[];
  working_directory: string | null;
  execution_mode: "background" | "interactive";
}
export interface TaskRun {
  run_id: string;
  state: "starting" | "unknown" | "running" | "completed" | "failed" | "stopped";
  started_at_ms: number;
  ended_at_ms: number | null;
  exit_code: number | null;
  definition?: TaskDefinition;
  interactive?: { session_id: string | null; instance_id: string; ctmux_socket: string; released: boolean };
}
export interface ManagedTask {
  task_id: string;
  definition: TaskDefinition;
  desired_state: "running" | "stopped";
  active_run: TaskRun | null;
  last_run: TaskRun | null;
}
export interface TaskDefinitionDraft {
  command_line?: string;
  definition_id: string;
  definition: TaskDefinition;
  scope?: TaskDefinitionScope;
  /** Missing means a legacy draft whose original revision must be reviewed. */
  base_revision?: string | null;
}
export type TaskDefinitionScope =
  | { kind: "global" }
  | { kind: "project"; project_root: string };
export interface TaskDefinitionCatalog {
  scope: TaskDefinitionScope;
  path: string;
  definitions: SavedTaskDefinition[];
}
export interface SavedTaskDefinition {
  definition_id: string;
  revision: string;
  definition: TaskDefinition;
}
export interface TaskReference {
  host_id: string;
  task_id: string;
  definition_id: string | null;
  definition_scope?: TaskDefinitionScope;
  applied_revision: string | null;
  is_default: boolean;
}
export type WorkspaceTab =
  | (SessionReference & { kind?: "session" })
  | { kind: "task"; host_id: string; task_id: string }
  | { kind: "task_definition"; definition_id: string };
export type TaskTab = Extract<WorkspaceTab, { kind: "task" }>;
export type TaskRequest =
  | { type: "list_tasks" }
  | { type: "show_task" | "start_task" | "stop_task" | "restart_task" | "remove_task"; task: string }
  | { type: "register_task"; task_id: string; definition: TaskDefinition }
  | { type: "update_task"; task: string; definition: TaskDefinition };
export type TaskResponse =
  | { type: "task_list"; tasks: ManagedTask[] }
  | { type: "task_created" | "task_status"; task: ManagedTask }
  | { type: "task_removed"; task_id: string };
export type TaskLogEvent =
  | { event_type: "log"; subscription_id: string; run_id: string; sequence: string; stream: "stdout" | "stderr"; data: number[] }
  | { event_type: "finished" }
  | { event_type: "error"; message: string };

export interface FloatBounds {
  left: number;
  top: number;
  width: number;
  height: number;
}

export type PaneAction =
  | { kind: "move"; side: "above" | "below" | "left" | "right"; percent: number; anchor_id: string }
  | { kind: "float"; bounds: FloatBounds }
  | { kind: "dock" | "detach" | "close" }
  | { kind: "undo"; ticket: string };
export interface PaneReceipt {
  session_id: string;
  view_id: string;
  terminal_id: string;
  revision: string;
  undo: { ticket: string; expires_at_ms: number } | null;
}

export type ViewLayout =
  | { kind: "layers"; tiled: ViewLayout | null; floating: { terminal_id: string; bounds: FloatBounds }[]; detached: string[] }
  | { kind: "terminal"; terminal_id: string }
  | { kind: "split"; axis: "horizontal" | "vertical"; children: ViewLayout[]; weights?: number[] };

export interface SessionView {
  session_name: string;
  session_id: string;
  view_id: string;
  revision: string;
  canvas_size: TerminalSize;
  zoomed_terminal_id: string | null;
  panes: { terminal_id: string; left: number; top: number; columns: number; rows: number }[];
  layout: ViewLayout;
  terminals: { terminal_id: string; name: string; next_sequence: Sequence; terminal_size: TerminalSize }[];
}

export type ViewAction =
  | { kind: "get"; session_id: string }
  | { kind: "split"; terminal_id: string; axis: "horizontal" | "vertical"; terminal_size: TerminalSize; working_directory: string | null }
  | { kind: "update"; session_id: string; expected_revision: string; layout: ViewLayout }
  | { kind: "promote"; terminal_id: string; name: string | null }
  | { kind: "merge"; source: string; destination: string }
  | { kind: "kill_terminal"; terminal_id: string };

export interface ArchivedTerminalInfo {
  terminal_id: string;
  reason: string;
  lines: string[];
  history_gap?: boolean;
}
export interface SessionArchive {
  session_id: string;
  name: string;
  host_key: string;
  archived_at_ms: number;
  expires_at_ms: number;
  terminals: ArchivedTerminalInfo[];
}
export type ArchiveAction =
  | { kind: "list" }
  | { kind: "save"; archive: SessionArchive }
  | { kind: "delete"; host_key: string; session_id: string }
  | { kind: "read"; host_key: string; session_id: string; terminal_id: string; offset: string };
export interface ArchiveLineStyles {
  line: number;
  spans: TerminalHistoryStyleSpan[];
}
export type ArchiveResponse = { kind: "list"; archives: SessionArchive[] } | { kind: "saved" } | { kind: "deleted" } | { kind: "output"; lines: string[]; styles?: ArchiveLineStyles[]; next_offset: string | null; history_gap: boolean };


export interface CachedSessionPresentation {
  terminal_id: string;
  checkpoint: TerminalCheckpoint;
  history: string[];
  history_deferred?: boolean;
  rows?: TerminalHistoryRow[];
  history_generation?: string;
  history_gap: boolean;
  history_limited?: boolean;
}
export type SessionArchiveMode = "close_tab" | "before_terminate" | "finish" | "use_saved";
export type SessionCacheAction =
  | { kind: "load"; host_key: string; session_id: string; terminal_id?: string; full_history?: boolean }
  | { kind: "archive"; host_key: string; session_id: string; reason: string; layout?: ViewLayout; target?: ConnectionTarget; mode?: SessionArchiveMode };
export type SessionCacheResponse =
  | { kind: "loaded"; cache: CachedSessionPresentation | null }
  | { kind: "archived"; daemon_snapshot?: boolean };


export type ComponentBundlePurpose = "local" | "upload";
export type ComponentBundlePhase = "verifying" | "selecting";
export interface ComponentBundle {
  bundle_id: string;
  target_triple: string;
  source: "ci" | "release" | "local";
  app_version: string;
  git_revision: string | null;
  dirty: boolean;
  compatible: boolean;
  included: boolean;
  local_use: "selected" | "available" | "unavailable";
  upload_use: "selected" | "available" | "unavailable";
  local_unavailable_reason: string | null;
  upload_unavailable_reason: string | null;
}
export interface ComponentBundlesSnapshot {
  bundles: ComponentBundle[];
  errors: string[];
}
export interface ComponentBundleSelection {
  bundle_id: string;
  target_triple: string;
  purpose: ComponentBundlePurpose;
}
export interface ComponentBundleSelectionResult extends ComponentBundleSelection {
  services_preserved: boolean;
}
