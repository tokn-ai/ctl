import { LocalizedError } from "../i18n/messages";
import type {
  AttachedTab,
  WorkspaceTab,
  TaskTab,
  SavedTaskDefinition,
  TaskDefinitionDraft,
  TaskDefinitionScope,
  TaskReference,
  ConnectionTarget,
  SessionReference,
  SessionSummary,
  ShellStateSummary,
  WorkspaceDocument,
  WorkspacePortForward,
  WorkspaceSidebarView,
  WorkspaceSshGateway,
  SshConnectionTarget,
  WorkspaceHost,
  WorkspaceConnectionMethod,
  LegacyWorkspaceHost,
  HostCatalogDocument,
  SshConfigHost,
  TailscaleDevice,
  RemoteIdentity,
} from "../../lib/types";
import { folderState } from "../../lib/shellState";
import { LOCAL_TARGET, LOCAL_WSL_TARGET, localTargets, sessionKey, targetKey } from "../targets/targets";
import { renderedTabOrder } from "../tabs/tabState";
import { rememberShellState } from "../shell/shellStateCache";
import { prependSession } from "../sessions/sessionListState";
import type { ClosedWorkspaceTab } from "./workspaceTabs";
import { expandSshRoute, hasVpnRoute, isHostRouteStep } from "./sshRoute";
import { hasKnownTerminalSize, knownTerminalSize, observedAt } from "../sessions/sessionObservation";
import { normalizeHostColor } from "./hostColor";
import {
  projectedTailscaleHost,
  resolveTailscaleMethod,
  tailscaleNodeId,
  TAILSCALE_UNAVAILABLE,
} from "./tailscaleProjection";

export { tailscaleHostId, tailscaleTarget } from "./tailscaleProjection";

export interface WorkspaceView {
  sidebar_view: WorkspaceSidebarView;
  task_drafts: TaskDefinitionDraft[];
  task_definitions: SavedTaskDefinition[];
  task_definition_scope: TaskDefinitionScope;
  task_references: TaskReference[];
  task_tabs: TaskTab[];
  tab_order: string[];
  pinned_tab_keys: string[];
  attached_tabs: readonly AttachedTab[];
  /** Window-local undo history. Only open tabs are written to the workspace. */
  closed_tabs: readonly ClosedWorkspaceTab[];
  targets: ConnectionTarget[];
  hosts: WorkspaceHost[];
  host_colors: Record<string, string>;
  sessions: SessionSummary[];
  tabs: SessionSummary[];
  active_tab_key: string | null;
  shell_states: ReadonlyMap<string, ShellStateSummary>;
  port_forwards: WorkspacePortForward[];
  ssh_gateways: WorkspaceSshGateway[];
}

export function emptyWorkspaceView(): WorkspaceView {
  const targets = localTargets();
  return {
    sidebar_view: "sessions",
    task_drafts: [],
    task_definitions: [],
    task_definition_scope: { kind: "global" },
    task_references: [],
    task_tabs: [],
    tab_order: [],
    pinned_tab_keys: [],
    attached_tabs: [],
    closed_tabs: [],
    targets,
    hosts: targets.map((target) => hostFromTarget(target)),
    host_colors: {},
    sessions: [],
    tabs: [],
    active_tab_key: null,
    shell_states: new Map(),
    port_forwards: [],
    ssh_gateways: [],
  };
}

export function withHostId(target: ConnectionTarget): ConnectionTarget {
  if (target.kind !== "ssh") return target;
  return { ...target, host_id: target.host_id ?? crypto.randomUUID() };
}

/** Provider identity and connection preferences belong to a method, not its address. */
export function connectionMethodOptions(source: Pick<WorkspaceConnectionMethod,
  "tailscale_node_id" | "ssh_config_alias" | "use_ssh_config_master">) {
  return {
    ...(source.tailscale_node_id ? { tailscale_node_id: source.tailscale_node_id } : {}),
    ...(source.ssh_config_alias ? { ssh_config_alias: source.ssh_config_alias } : {}),
    ...(source.use_ssh_config_master !== undefined ? { use_ssh_config_master: source.use_ssh_config_master } : {}),
  };
}

export function usesSshConfigMaster(target: SshConnectionTarget): boolean {
  return target.remote_platform !== "windows" && !hasVpnRoute(target) &&
    !target.gateways?.some((gateway) => gateway.kind === "socks5" || Boolean(gateway.hostname)) &&
    (target.use_ssh_config_master ?? Boolean(target.ssh_config_alias));
}

/** Keep transport details out of the host's stable identity. */
export function connectionSettings(target: SshConnectionTarget): SshConnectionTarget {
  return {
    kind: "ssh",
    destination: target.destination,
    ...(target.remote_platform === "windows" ? { remote_platform: target.remote_platform } : {}),
    ...(target.hostname ? { hostname: target.hostname } : {}),
    ...(target.user ? { user: target.user } : {}),
    ...(target.port ? { port: target.port } : {}),
    ...(target.identity_file ? { identity_file: target.identity_file } : {}),
    ...(target.vpn_connection_id ? { vpn_connection_id: target.vpn_connection_id } : {}),
    ...(target.gateway_route?.length ? { gateway_route: target.gateway_route } : {}),
  };
}

export function hostFromTarget(target: ConnectionTarget, name?: string): WorkspaceHost {
  if (target.kind !== "ssh") return {
    host_id: target.kind === "local" ? "local" : target.host_id,
    name: target.kind === "local" ? "Local" : "Local WSL",
    connection_methods: [], preferred_method_id: null,
  };
  const method_id = target.tailscale_node_id ? target.method_id ?? "tailscale" : "default";
  return {
    host_id: target.host_id ?? crypto.randomUUID(),
    name: name ?? target.host_name ?? target.destination,
    remote_info: target.remote_info,
    connection_methods: [{
      method_id,
      name: target.tailscale_node_id ? "Tailscale" : "SSH",
      target: connectionSettings(target),
      ...connectionMethodOptions(target),
    }],
    preferred_method_id: method_id,
  };
}

export function normalizeWorkspaceHost(host: WorkspaceHost | LegacyWorkspaceHost): WorkspaceHost {
  return "target" in host
    ? hostFromTarget(host.target.kind === "ssh" ? { ...host.target, host_id: host.host_id } : host.target)
    : host;
}

export function hostTarget(
  host: WorkspaceHost,
  gateways: readonly WorkspaceSshGateway[],
  method_id = host.preferred_method_id,
  hosts: readonly WorkspaceHost[] = [],
): ConnectionTarget {
  if (host.host_id === "local") return LOCAL_TARGET;
  if (host.host_id === LOCAL_WSL_TARGET.host_id && !host.connection_methods.length) return LOCAL_WSL_TARGET;
  const method = host.connection_methods.find((item) => item.method_id === method_id);
  if (!method) throw new LocalizedError("workspace.choose_method", { host: host.name });
  if (host.source === "unavailable" || method.target.unavailable) return {
    ...connectionSettings(method.target),
    host_id: host.host_id,
    host_name: host.name,
    method_id: method.method_id,
    ...connectionMethodOptions(method),
    remote_info: expectedHostIdentity(host),
    unavailable: method.target.unavailable ?? "This host is no longer available. Restore its saved definition before connecting.",
  };
  const target: SshConnectionTarget = {
    ...connectionSettings(method.target),
    host_id: host.host_id,
    host_name: host.name,
    method_id: method.method_id,
    ...connectionMethodOptions(method),
    ...(expectedHostIdentity(host) ? { remote_info: expectedHostIdentity(host) } : {}),
  };
  try {
    return resolveSshGateways(target, gateways, hosts);
  } catch (failure) {
    return { ...target, unavailable: failure instanceof Error ? failure.message : "This connection route could not be resolved." };
  }
}

export function expectedHostIdentity(host: WorkspaceHost): RemoteIdentity | undefined {
  return host.expected_remote_info ?? host.remote_info;
}

export function isVirtualHost(host: WorkspaceHost): boolean {
  return host.source === "ssh_config" || host.source === "tailscale";
}

/** Built-in hosts have no editable or discoverable SSH connection method. */
export function isBuiltinHost(host: WorkspaceHost): boolean {
  return host.host_id === "local" || (host.host_id === LOCAL_WSL_TARGET.host_id && !host.connection_methods.length);
}

/** Discovery offers connection choices; the sidebar shows hosts already in use. */
export function workspaceSidebarTargets(view: WorkspaceView): ConnectionTarget[] {
  const referenced = new Set([
    ...[...view.sessions, ...view.tabs].flatMap(({ target }) =>
      target.kind === "ssh" && target.host_id ? [target.host_id] : []),
    ...view.task_references.map((reference) => reference.host_id),
    ...view.task_tabs.map((tab) => tab.host_id),
    ...view.port_forwards.map((forward) => forward.host_id),
    ...linkedHostIds(view.hosts),
  ]);
  const hosts = new Map(view.hosts.map((host) => [host.host_id, host]));
  return view.targets.filter((target) => {
    if (target.kind !== "ssh") return true;
    const host = target.host_id ? hosts.get(target.host_id) : undefined;
    return !host || !isVirtualHost(host) || Boolean(expectedHostIdentity(host)) || referenced.has(host.host_id);
  });
}

const SSH_CONFIG_PREFIX = "ssh-config:";

export function projectedHostId(alias: string): string {
  return `${SSH_CONFIG_PREFIX}${encodeURIComponent(alias)}`;
}

function projectedAlias(host_id: string): string | null {
  if (!host_id.startsWith(SSH_CONFIG_PREFIX)) return null;
  try {
    return decodeURIComponent(host_id.slice(SSH_CONFIG_PREFIX.length));
  } catch {
    return null;
  }
}

function projectedHost(alias: string): WorkspaceHost {
  return {
    host_id: projectedHostId(alias),
    name: alias,
    source: "ssh_config",
    preferred_method_id: "ssh_config",
    connection_methods: [{
      method_id: "ssh_config",
      name: "SSH config",
      ssh_config_alias: alias,
      target: { kind: "ssh", destination: alias },
    }],
  };
}

function isPureAliasTarget(target: SshConnectionTarget, alias: string): boolean {
  return target.destination === alias && !target.hostname && !target.user &&
    !target.port && !target.identity_file && !target.vpn_connection_id && !target.gateway_route?.length &&
    !target.gateways?.length;
}

/** Migrate only alias-based methods; matching display names are not provenance. */
function restoreSshConfigBinding(
  method: WorkspaceConnectionMethod,
  original_alias: string | null,
  aliases: ReadonlySet<string>,
): WorkspaceConnectionMethod {
  if (method.tailscale_node_id || method.ssh_config_alias) return method;
  const alias = method.target.destination;
  if ((original_alias === alias && !method.target.hostname) ||
    (aliases.has(alias) && isPureAliasTarget(method.target, alias))) {
    return { ...method, ssh_config_alias: alias };
  }
  return method;
}

/** Saving a customization claims the projected identity without renaming references. */
export function promoteHost(host: WorkspaceHost): WorkspaceHost {
  if (host.source === "unavailable") throw new LocalizedError("workspace.restore_first");
  return {
    ...host,
    source: "saved",
    ...(expectedHostIdentity(host) ? { remote_info: expectedHostIdentity(host) } : {}),
  };
}

function referencedHostIds(document: WorkspaceDocument): Set<string> {
  return new Set([
    ...document.sessions.map((session) => session.host_id),
    ...(document.task_references ?? []).map((task) => task.host_id),
    ...(document.port_forwards ?? []).map((forward) => forward.host_id),
    ...document.tabs.flatMap((tab) => "host_id" in tab ? [tab.host_id] : []),
  ]);
}

function linkedHostIds(hosts: readonly WorkspaceHost[]): string[] {
  return hosts.flatMap((host) => host.connection_methods.flatMap((method) =>
    (method.target.gateway_route ?? []).flatMap((step) => isHostRouteStep(step) ? [step.host_id] : [])));
}

function composeHosts(
  document: WorkspaceDocument,
  catalog: HostCatalogDocument | undefined,
  ssh_config_hosts: readonly SshConfigHost[],
  tailscale_devices: readonly TailscaleDevice[],
  tailscale_unavailable: string,
): WorkspaceHost[] {
  const saved = catalog?.hosts ?? (document.hosts ?? []).map(normalizeWorkspaceHost);
  const referenced = referencedHostIds(document);
  for (const host_id of linkedHostIds(saved)) referenced.add(host_id);
  const aliases = new Set(ssh_config_hosts.map((host) => host.destination));
  const devices = new Map(tailscale_devices.map((device) => [device.node_id, device]));
  const hosts = new Map<string, WorkspaceHost>(localTargets().map((target) => {
    const host = hostFromTarget(target);
    return [host.host_id, host];
  }));
  for (const host of saved) {
    if (hosts.has(host.host_id)) continue;
    const original_alias = projectedAlias(host.host_id);
    const { tailscale_device: _previous_device, ...saved_host } = host;
    const device = devices.get(host.connection_methods.find((method) => method.method_id === host.preferred_method_id)?.tailscale_node_id ?? "")
      ?? host.connection_methods.flatMap((method) => method.tailscale_node_id ? [devices.get(method.tailscale_node_id)] : []).find(Boolean);
    hosts.set(host.host_id, {
      ...saved_host,
      source: "saved",
      ...(device ? { tailscale_device: device } : {}),
      connection_methods: host.connection_methods.map((saved_method) => {
        const method = restoreSshConfigBinding(saved_method, original_alias, aliases);
        if (method.tailscale_node_id) return resolveTailscaleMethod(method, devices.get(method.tailscale_node_id), tailscale_unavailable);
        if (method.ssh_config_alias && !aliases.has(method.ssh_config_alias) && !method.target.hostname) {
          return { ...method, target: {
              ...method.target,
              unavailable: `The SSH config alias ${method.ssh_config_alias} is missing. Restore it in ~/.ssh/config before connecting.`,
            } };
        }
        return method;
      }),
    });
  }
  for (const { destination } of ssh_config_hosts) {
    const projected = projectedHost(destination);
    if (!referenced.has(projected.host_id) && saved.some((host) =>
      host.connection_methods.some((method) => isPureAliasTarget(method.target, destination)))) continue;
    if (!hosts.has(projected.host_id)) hosts.set(projected.host_id, projected);
  }
  for (const device of tailscale_devices) {
    const projected = projectedTailscaleHost(device);
    if (!referenced.has(projected.host_id) && saved.some((host) =>
      host.connection_methods.some((method) => method.tailscale_node_id === device.node_id))) continue;
    if (!hosts.has(projected.host_id)) hosts.set(projected.host_id, projected);
  }
  for (const host_id of referenced) {
    if (hosts.has(host_id)) continue;
    const alias = projectedAlias(host_id);
    const node_id = tailscaleNodeId(host_id);
    const name = alias ?? node_id ?? host_id;
    const unavailable = node_id ? tailscale_unavailable : alias
      ? `The SSH config alias ${alias} is missing. Restore it in ~/.ssh/config before connecting.`
      : "This saved host is missing from hosts.json. Restore its definition before connecting.";
    hosts.set(host_id, {
      host_id,
      name,
      source: "unavailable",
      preferred_method_id: "unavailable",
      connection_methods: [{
        method_id: "unavailable", name: "Unavailable",
        ...(node_id ? { tailscale_node_id: node_id } : {}),
        ...(alias ? { ssh_config_alias: alias } : {}),
        target: { kind: "ssh", destination: name, unavailable },
      }],
    });
  }
  for (const observation of document.host_identities ?? []) {
    const host = hosts.get(observation.host_id);
    if (host && !isBuiltinHost(host))
      hosts.set(host.host_id, { ...host, expected_remote_info: observation.remote_info });
  }
  return [...hosts.values()];
}

/** Save connections and appearance preferences without copying discovery definitions or runtime state. */
export function hostCatalogDocument(view: WorkspaceView): HostCatalogDocument {
  const has_colors = Object.keys(view.host_colors).length > 0;
  return {
    schema_version: has_colors ? 2 : 1,
    ...(has_colors ? { host_colors: { ...view.host_colors } } : {}),
    hosts: view.hosts
      .filter((host) => !isBuiltinHost(host) && (!host.source || host.source === "saved"))
      .map((host) => ({
        host_id: host.host_id,
        name: host.name,
        preferred_method_id: host.preferred_method_id,
        ...(host.remote_info ? { remote_info: host.remote_info } : {}),
        connection_methods: host.connection_methods.map((method) => ({
          method_id: method.method_id,
          name: method.name,
          ...connectionMethodOptions(method),
          target: connectionSettings(method.target),
        })),
      })),
    ssh_gateways: view.ssh_gateways.map((gateway) => ({
      gateway_id: gateway.gateway_id,
      name: gateway.name,
      ...(gateway.kind === "socks5" ? { kind: "socks5" as const } : {}),
      destination: gateway.destination,
      ...(gateway.hostname ? { hostname: gateway.hostname } : {}),
      ...(gateway.user ? { user: gateway.user } : {}),
      ...(gateway.port ? { port: gateway.port } : {}),
      ...(gateway.identity_file ? { identity_file: gateway.identity_file } : {}),
      ...(gateway.remote_info ? { remote_info: gateway.remote_info } : {}),
    })),
  };
}

/** Refresh discovery while retaining selected transports and observed session state. */
export function refreshHostCatalog(
  view: WorkspaceView,
  catalog: HostCatalogDocument,
  ssh_config_hosts: readonly SshConfigHost[],
  tailscale_devices: readonly TailscaleDevice[] = [],
  tailscale_unavailable = TAILSCALE_UNAVAILABLE,
): WorkspaceView {
  const restored = restoreWorkspace(workspaceDocument(view), catalog, ssh_config_hosts, tailscale_devices, tailscale_unavailable);
  const previousHosts = new Map(view.hosts.map((host) => [host.host_id, host]));
  const hosts = restored.hosts.map((host) => {
    const previous = previousHosts.get(host.host_id);
    return {
      ...host,
      ...(host.source === "unavailable" && previous ? { name: previous.name } : {}),
      ...(previous && expectedHostIdentity(previous)
        ? { expected_remote_info: expectedHostIdentity(previous) } : {}),
    };
  });
  const targets = hosts.map((host) => {
    const next = hostTarget(host, catalog.ssh_gateways, undefined, hosts);
    const previous = view.targets.find((target) => targetKey(target) === targetKey(next));
    if (next.kind !== "ssh" || previous?.kind !== "ssh") return next;
    // A discovery placeholder has no transport to preserve. Resolve the full
    // selected route, including any linked hops that were missing at startup.
    if (previous.method_id === "unavailable" && previous.unavailable) return next;
    const selected_method = host.connection_methods.find((method) => method.method_id === previous.method_id);
    const selected = selected_method && selected_method.method_id !== host.preferred_method_id
      ? hostTarget(host, catalog.ssh_gateways, selected_method.method_id, hosts)
      : next;
    if (selected.kind !== "ssh" || previous.unavailable && selected_method) return selected;
    const unavailable = host.source === "unavailable" || selected_method ? selected.unavailable : previous.unavailable;
    const { unavailable: _previous_unavailable, ...snapshot } = previous;
    return {
      ...snapshot,
      host_name: host.name,
      remote_info: expectedHostIdentity(host),
      ...(unavailable ? { unavailable } : {}),
    };
  });
  const byKey = new Map(targets.map((target) => [targetKey(target), target]));
  const remap = (session: SessionSummary): SessionSummary => ({
    ...session, target: byKey.get(targetKey(session.target)) ?? session.target,
  });
  return {
    ...view, hosts, targets, host_colors: { ...catalog.host_colors }, ssh_gateways: catalog.ssh_gateways,
    sessions: view.sessions.map(remap), tabs: view.tabs.map(remap),
  };
}

/** Editing metadata never changes the transport used by existing sessions. */
export function updateHostSettings(view: WorkspaceView, host: WorkspaceHost): WorkspaceView {
  if (!view.hosts.some((known) => known.host_id === host.host_id))
    throw new LocalizedError("workspace.host_missing");
  const rename = (target: ConnectionTarget): ConnectionTarget =>
    target.kind === "ssh" && target.host_id === host.host_id
      ? { ...target, host_name: host.name }
      : target;
  return {
    ...view,
    hosts: view.hosts.map((known) => known.host_id === host.host_id ? host : known),
    targets: view.targets.map(rename),
    sessions: view.sessions.map((session) => ({ ...session, target: rename(session.target) })),
    tabs: view.tabs.map((session) => ({ ...session, target: rename(session.target) })),
  };
}

// Match the workspace writer's byte limit and control character check.
function validWorkspaceText(value: string): boolean {
  return !!value && !/[\u0000-\u001f\u007f-\u009f]/.test(value) && new TextEncoder().encode(value).length <= 4096;
}

/** Appearance does not claim a discovered host or rewrite its connection settings. */
export function updateHostColor(view: WorkspaceView, host_id: string, color: string | undefined): WorkspaceView {
  if (!validWorkspaceText(host_id)) throw new LocalizedError("workspace.invalid_identity");
  const normalized = normalizeHostColor(color);
  if (color !== undefined && !normalized) throw new LocalizedError("workspace.invalid_color");
  const host_colors = normalized ? { ...view.host_colors, [host_id]: normalized } : { ...view.host_colors };
  if (!normalized) delete host_colors[host_id];
  return { ...view, host_colors };
}

export function withCreatedSession(
  view: WorkspaceView,
  session: SessionSummary,
  cwd: string | null = null,
  display?: string,
): WorkspaceView {
  const sessions = prependSession(view.sessions, session);
  // Only the host can resolve a relative path or the default home directory.
  const absolute = cwd && (cwd.startsWith("/") || /^[A-Za-z]:[\\/]/.test(cwd) || /^\\\\[^\\]+\\[^\\]+/.test(cwd));
  if (!absolute || !validWorkspaceText(cwd)) return { ...view, sessions };
  const folder = folderState(cwd, display && display !== cwd && validWorkspaceText(display) ? display : null);
  return { ...view, sessions, shell_states: rememberShellState(view.shell_states, sessionKey(session), folder) };
}

export function resolveSshGateways(
  target: SshConnectionTarget,
  gateways: readonly WorkspaceSshGateway[],
  hosts: readonly WorkspaceHost[] = [],
): SshConnectionTarget {
  const { gateways: _current, ...persistedTarget } = target;
  const route = expandSshRoute(target, gateways, hosts);
  const resolved = target.vpn_connection_id ? route.slice(1) : route;
  return resolved.length > 0
    ? { ...persistedTarget, gateways: resolved }
    : persistedTarget;
}

export function sessionReference(session: SessionSummary): SessionReference {
  return {
    host_id:
      session.target.kind === "local" ? "local" : session.target.host_id!,
    session_id: session.session_id,
  };
}

export function workspaceTabKey(reference: WorkspaceTab): string {
  if (reference.kind === "task")
    return `task:${reference.host_id}:${reference.task_id}`;
  if (reference.kind === "task_definition")
    return `definition:${reference.definition_id}`;
  return JSON.stringify([
    reference.host_id === "local" ? "local" : `host:${reference.host_id}`,
    reference.session_id,
  ]);
}

export function restoreWorkspace(
  document: WorkspaceDocument,
  catalog?: HostCatalogDocument,
  ssh_config_hosts: readonly SshConfigHost[] = [],
  tailscale_devices: readonly TailscaleDevice[] = [],
  tailscale_unavailable = TAILSCALE_UNAVAILABLE,
): WorkspaceView {
  const ssh_gateways = catalog?.ssh_gateways ?? document.ssh_gateways ?? [];
  const hosts = composeHosts(document, catalog, ssh_config_hosts, tailscale_devices, tailscale_unavailable);
  const targets = hosts.map((host) => hostTarget(host, ssh_gateways, undefined, hosts));
  const targetsById = new Map(
    targets.map((target) => [
      target.kind === "local" ? "local" : target.host_id!,
      target,
    ]),
  );
  const shell_states = new Map<string, ShellStateSummary>();
  const sessions: SessionSummary[] = document.sessions.map((saved) => {
    const session: SessionSummary = {
      target: targetsById.get(saved.host_id)!,
      session_id: saved.session_id,
      name: saved.name,
      status: "unknown",
      next_sequence: "0",
      terminal_size: knownTerminalSize(saved.last_known_terminal_size)
        ? saved.last_known_terminal_size : {
        columns: 80,
        rows: 24,
        pixel_width: null,
        pixel_height: null,
      },
      terminal_size_known: knownTerminalSize(saved.last_known_terminal_size),
      ...(observedAt(saved) !== null ? { last_seen_at_ms: observedAt(saved) } : {}),
    };
    if (saved.last_known_cwd) {
      shell_states.set(sessionKey(session), folderState(saved.last_known_cwd, saved.last_known_cwd_display));
    }
    return session;
  });
  const byKey = new Map(
    sessions.map((session) => [sessionKey(session), session]),
  );
  const task_tabs = document.tabs.filter((tab): tab is TaskTab => tab.kind === "task");
  const tabs = document.tabs
    .filter((tab): tab is SessionReference => !tab.kind || tab.kind === "session")
    .flatMap((reference) => {
      const session = byKey.get(workspaceTabKey(reference));
      return session ? [session] : [];
    });
  const open_keys = [...tabs.map(sessionKey), ...task_tabs.map(workspaceTabKey)];
  const saved_pins = document.pinned_tabs?.map(workspaceTabKey) ?? [];
  const tab_order = renderedTabOrder(document.tabs.map(workspaceTabKey), open_keys, saved_pins);
  const pinned_keys = new Set(saved_pins);
  const active = document.active_tab;
  // Older workspaces only opened the selected local shell on launch.
  const attached_tabs = document.schema_version < 10
    ? active && "session_id" in active && active.host_id === "local"
      ? [{ host_id: active.host_id, session_id: active.session_id, resize_with_window: false }]
      : []
    : document.attached_tabs ?? [];
  return {
    targets,
    hosts,
    host_colors: { ...catalog?.host_colors },
    ssh_gateways,
    port_forwards: document.port_forwards ?? [],
    sessions,
    shell_states,
    sidebar_view:
      document.sidebar_view ??
      (document.active_tab?.kind === "task_definition" ? "tasks" : "sessions"),
    task_drafts: document.task_drafts ?? [],
    task_definitions: document.task_definitions ?? [],
    task_definition_scope: document.task_definition_scope ?? { kind: "global" },
    task_references: document.task_references ?? [],
    task_tabs,
    pinned_tab_keys: tab_order.filter((key) => pinned_keys.has(key)),
    attached_tabs,
    closed_tabs: [],
    tab_order,
    tabs,
    active_tab_key:
      document.active_tab?.kind === "task_definition"
        ? (tab_order[0] ?? null)
        : document.active_tab
          ? workspaceTabKey(document.active_tab)
          : null,
  };
}

/** Deliberate allowlist: no terminal bytes, live status, command line, or secrets. */
export function workspaceDocument(
  view: WorkspaceView,
  workspace_id = "default",
): WorkspaceDocument {
  const sessions = view.sessions;
  const sessionKeys = new Set(sessions.map(sessionKey));
  const tabs = view.tabs.filter((tab) => sessionKeys.has(sessionKey(tab)));
  const allTabs: WorkspaceTab[] = [
    ...tabs.map((tab) => ({
      ...sessionReference(tab),
      kind: "session" as const,
    })),
    ...view.task_tabs.filter((tab) =>
      view.task_references.some(
        (item) => item.host_id === tab.host_id && item.task_id === tab.task_id,
      ),
    ),
  ];
  const by_key = new Map(allTabs.map((tab) => [workspaceTabKey(tab), tab]));
  const order = renderedTabOrder(view.tab_order, [...by_key.keys()], view.pinned_tab_keys);
  const ordered_tabs = order.map((key) => by_key.get(key)!);
  const pinned_keys = new Set(view.pinned_tab_keys);
  const pinned_tabs = ordered_tabs.filter((tab) => pinned_keys.has(workspaceTabKey(tab)));
  const attached_tabs = view.attached_tabs.filter((tab) => by_key.has(workspaceTabKey(tab)));
  const active = view.active_tab_key === null ? null : by_key.get(view.active_tab_key);
  const referenced = new Set([
    ...sessions.map((session) => sessionReference(session).host_id),
    ...view.task_references.map((task) => task.host_id),
    ...view.port_forwards.map((forward) => forward.host_id),
    ...linkedHostIds(view.hosts),
  ]);
  return {
    schema_version: 10,
    host_identities: view.hosts.flatMap((host) => !isBuiltinHost(host) &&
      referenced.has(host.host_id) && expectedHostIdentity(host)
      ? [{ host_id: host.host_id, remote_info: expectedHostIdentity(host)! }] : []),
    port_forwards: view.port_forwards,
    sidebar_view: view.sidebar_view,
    task_drafts: view.task_drafts,
    task_definition_scope: view.task_definition_scope,
    task_references: view.task_references,
    workspace_id,
    sessions: sessions.map((session) => {
      const shell = view.shell_states.get(sessionKey(session));
      return {
        ...sessionReference(session),
        name: session.name,
        last_known_cwd: shell?.cwd ?? null,
        last_known_cwd_display: shell?.cwd_display ?? null,
        ...(observedAt(session) !== null ? {
          last_seen_at_ms: observedAt(session),
        } : {}),
        ...(hasKnownTerminalSize(session) ? { last_known_terminal_size: session.terminal_size } : {}),
      };
    }),
    tabs: ordered_tabs,
    ...(pinned_tabs.length > 0 ? { pinned_tabs } : {}),
    ...(attached_tabs.length > 0 ? { attached_tabs } : {}),
    active_tab: active ?? null,
  };
}
