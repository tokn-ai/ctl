import type { VpnObservation } from "../../features/vpn/status";
import { message, LocalizedError, type DisplayText } from "../../features/i18n/messages";
import { useLocale } from "../../features/i18n/LocaleContext";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import { UpdateComponentsDialog } from "../components/UpdateComponentsDialog";
import { QuickInput, type QuickInputMode } from "../commands/QuickInput";
import { promptMode, promptTitle, promptWarning } from "./sshPrompt";
import { GatewayRouteDialog } from "./GatewayRouteDialog";
import { SshRemotePlatformSelect } from "./SshRemotePlatformSelect";
import { tailscaleDeviceDetail } from "./hostChoices";
import { connectionMethodOptions, connectionSettings, isBuiltinHost, resolveSshGateways, tailscaleTarget } from "../../features/workspace/workspaceModel";
import { vpnRouteDetail } from "../../features/vpn/status";
import { hasVpnRoute, localVpnConnectionId } from "../../features/workspace/sshRoute";
import { sameSshEndpoint } from "../../features/workspace/remoteRecovery";
import { remoteVpnUpdateOwner, vpnSignInRecovery, type VpnSignIn } from "../../features/workspace/remoteVpnRecovery";
import { parseHostAddress } from "../../features/targets/hostAddress";
import { useSshIdentityFiles } from "../../features/targets/useSshIdentityFiles";
import {
  appLocalSshTarget,
  configuredSshTarget,
} from "../../features/targets/targets";
import { errorCode, localizedErrorText } from "../../lib/errors";
import {
  cancelSshProbe,
  forgetSshCredentials,
  openVpnSignIn,
  restartRemoteCtmux,
  checkRemoteCtmuxRestart,
  probeSshHost,
  respondSshPrompt,
  saveSshConfigHost,
} from "../../lib/tauri";
import type {
  ConnectionTarget,
  RemoteIdentity,
  SshHostDefinition,
  SshHostStorage,
  SshPrompt,
  SshConnectionTarget,
  SshRemotePlatform,
  SshGatewayRouteStep,
  WorkspaceSshGateway,
  WorkspaceHost,
  HostConnectionChange,
  TailscaleDevice,
  VpnConnection,
  VpnStatus,
} from "../../lib/types";

export interface SshHostFlowProps {
  /** Authenticate and inspect or update components without opening a terminal. */
  component_mode?: "inspect" | "update";
  on_components_complete?(updated: boolean): void;
  suggestions: readonly string[];
  tailscaleDevices?: readonly TailscaleDevice[];
  discoveryLoading?: boolean;
  discoveryFailed?: boolean;
  warning: string | null;
  target?: ConnectionTarget;
  /** Begin verification on mount when a target was already selected. */
  autoConnect?: boolean;
  /** Only a connection started from the method picker can return to it. */
  retry_method?: { label: string; onChange(): void };
  onConnectionChange?: HostConnectionChange;
  updateRequired?: boolean;
  complex?: boolean;
  /** Edit connection settings without entering the reconnect flow. */
  initialTarget?: SshConnectionTarget;
  /** Reuse the preferred SSH endpoint when adding a method with no address. */
  default_target?: SshConnectionTarget;
  editing_host_id?: string | null;
  expectedIdentity?: RemoteIdentity;
  onSaveNewHost?(
    name: string,
    target: SshConnectionTarget,
    remote_info: RemoteIdentity,
    gateways?: WorkspaceSshGateway[],
  ): Promise<void>;
  onSaveConnection?(
    target: SshConnectionTarget,
    gateways: WorkspaceSshGateway[],
    remote_info: RemoteIdentity,
  ): Promise<void>;
  gateways?: readonly WorkspaceSshGateway[];
  hosts?: readonly WorkspaceHost[];
  vpn_connections?: readonly VpnConnection[];
  vpn_statuses?: readonly VpnStatus[];
  vpn_observation?: VpnObservation;
  vpn_loading?: boolean;
  vpn_error?: string | null;
  onSaveRoutedHost?(
    target: SshConnectionTarget,
    gateways: WorkspaceSshGateway[],
    remote_info: RemoteIdentity,
  ): Promise<void>;
  onVerified?(
    target: ConnectionTarget,
    remote_info: RemoteIdentity,
  ): Promise<ConnectionTarget | null>;
  onActivateHost?(
    destination: string,
    remote_info: RemoteIdentity,
  ): boolean | Promise<boolean>;
  onSaveHost?(
    definition: SshHostDefinition,
    storage: SshHostStorage,
    remote_info: RemoteIdentity,
  ): Promise<void>;
  onConnected?(target: ConnectionTarget): void;
  onClose(outcome?: "connected"): void;
}

type Step =
  | "host"
  | "name"
  | "ssh_user"
  | "route"
  | "connect_through"
  | "auth"
  | "identity"
  | "restart_confirm"
  | "restarting"
  | "progress"
  | "storage"
  | "save_retry"
  | "retry"
  | "update"
  | "reconnect";

export function SshHostFlow({
  suggestions,
  component_mode,
  on_components_complete,
  tailscaleDevices = [],
  discoveryLoading = false,
  discoveryFailed = false,
  warning,
  target,
  autoConnect = false,
  retry_method,
  onConnectionChange,
  updateRequired = false,
  complex = false,
  initialTarget,
  default_target,
  editing_host_id,
  expectedIdentity,
  onSaveNewHost,
  onSaveConnection,
  gateways = [],
  hosts = [],
  vpn_connections = [],
  vpn_statuses = [],
  vpn_observation,
  vpn_loading = false,
  vpn_error,
  onSaveRoutedHost,
  onActivateHost,
  onVerified,
  onSaveHost,
  onConnected,
  onClose,
}: SshHostFlowProps) {
  const { t, locale, formatText } = useLocale();
  const editingConnection = Boolean(onSaveConnection);
  const preferred_endpoint = editingConnection && !initialTarget ? default_target : undefined;
  const windows_client = /^Win/i.test(navigator.platform);
  const can_manage_target = !windows_client && (target?.kind !== "ssh" || target.remote_platform !== "windows");
  const opens_update = can_manage_target && (updateRequired || component_mode === "update");
  const availableTailscaleDevices = discoveryLoading ? [] : tailscaleDevices.filter((device) => device.online === true);
  const missingDevice = discoveryFailed ? "target.tailscale_discovery_failed" : "ssh_flow.device_offline";
  const needsSshUser = target?.kind === "ssh" && Boolean(target.tailscale_node_id) && !target.remote_info && !target.user;
  const [step, setStep] = useState<Step>(() => {
    if (opens_update) return "update";
    if (needsSshUser) return "ssh_user";
    if (target) return autoConnect ? "progress" : "reconnect";
    return complex || editingConnection ? "route" : "host";
  });
  const identityFiles = useSshIdentityFiles(step === "identity" || (editingConnection && step === "route"));
  const [address, setAddress] = useState(() => initialTarget ? targetAddress(initialTarget) : "");
  const [hostName, setHostName] = useState("");
  const [hostAlias, setHostAlias] = useState(initialTarget?.hostname ? initialTarget.destination : "");
  const [hostIdentityFile, setHostIdentityFile] = useState(initialTarget?.identity_file ?? "");
  const [remote_platform, setRemotePlatform] = useState<SshRemotePlatform | undefined>(initialTarget?.remote_platform ?? preferred_endpoint?.remote_platform);
  const [sshConfigMaster, setSshConfigMaster] = useState(initialTarget?.use_ssh_config_master);
  const [exportToSshConfig, setExportToSshConfig] = useState(false);
  const [definition, setDefinition] = useState<SshHostDefinition>({
    alias: "",
    hostname: "",
    user: null,
    port: null,
    identity_file: null,
  });
  const [draftGateways, setDraftGateways] = useState<WorkspaceSshGateway[]>(
    () => gateways.map((gateway) => ({ ...gateway })),
  );
  const draftGatewaysRef = useRef(draftGateways);
  const originalGatewayIds = useRef(gateways.map((gateway) => gateway.gateway_id));
  const [vpnConnectionId, setVpnConnectionId] = useState(initialTarget?.vpn_connection_id);
  const [gatewayRoute, setGatewayRoute] = useState<SshGatewayRouteStep[]>(initialTarget?.gateway_route ?? []);
  const [error, setError] = useState<DisplayText | null>(null);
  const [vpn_sign_in, setVpnSignIn] = useState<VpnSignIn | null>(null);
  const [vpn_update_owner, setVpnUpdateOwner] = useState<ReturnType<typeof remoteVpnUpdateOwner>>(null);
  const [opening_vpn_sign_in, setOpeningVpnSignIn] = useState(false);
  const [prompt, setPrompt] = useState<SshPrompt | null>(null);
  const [saving, setSaving] = useState(false);
  const [canInstallAgent, setCanInstallAgent] = useState(opens_update);
  const [pending_update, setPendingUpdate] = useState<{ target: ConnectionTarget; reconnect_candidate: ConnectionTarget } | null>(null);
  const attemptRef = useRef<string | null>(null);
  const identityRef = useRef<RemoteIdentity | null>(null);
  const [needsUpdate, setNeedsUpdate] = useState(opens_update);
  const restartingRef = useRef(false);
  const componentsUpdatedRef = useRef<ConnectionTarget | null>(null);
  const [needsDaemonRestart, setNeedsDaemonRestart] = useState(false);
  const candidateRef = useRef<ConnectionTarget | null>(target ?? null);
  const configuredRef = useRef(false);
  const selectedProviderTargetRef = useRef<SshConnectionTarget | null>(null);
  const [pendingDiscovery, setPendingDiscovery] = useState<
    { kind: "select"; choice: string } | { kind: "connect" } | null
  >(null);
  const closedRef = useRef(false);
  const uncommittedTargetRef = useRef<ConnectionTarget | null>(null);

  function forgetUncommitted() {
    const candidate = uncommittedTargetRef.current;
    uncommittedTargetRef.current = null;
    if (candidate) void forgetSshCredentials(candidate).catch(() => undefined);
  }

  function cancelAttempt() {
    const attempt = attemptRef.current;
    attemptRef.current = null;
    if (attempt) void cancelSshProbe(attempt).catch(() => undefined);
    if (attempt && candidateRef.current) onConnectionChange?.(candidateRef.current, "cancelled");
  }

  useEffect(() => {
    closedRef.current = false;
    let mounted = true;
    if (autoConnect && target && !opens_update && !needsSshUser) {
      // Wait for StrictMode's setup/cleanup replay before starting one probe.
      void Promise.resolve().then(() => {
        if (mounted && !closedRef.current) void connect(target);
      });
    }
    return () => {
      mounted = false;
      closedRef.current = true;
      cancelAttempt();
      forgetUncommitted();
    };
  }, []);

  function close() {
    if (saving) return;
    closedRef.current = true;
    cancelAttempt();
    forgetUncommitted();
    onClose();
  }

  async function connect(candidate: ConnectionTarget) {
    if (candidate.kind === "ssh" && expectedIdentity) {
      candidate = { ...candidate, remote_info: expectedIdentity };
    }
    if (component_mode && candidate.kind === "ssh" && candidate.remote_platform === "windows") {
      setError(message("ssh_flow.windows_direct"));
      setStep("retry");
      return;
    }
    cancelAttempt();
    if (uncommittedTargetRef.current !== candidate) forgetUncommitted();
    // Methods may share credentials with another saved route. Only the legacy
    // standalone-host flow owns credentials it can safely discard on cancel.
    if (!target && !initialTarget && !onSaveConnection && !onSaveNewHost) uncommittedTargetRef.current = candidate;
    candidateRef.current = candidate;
    onConnectionChange?.(candidate, "connecting");
    const attempt = crypto.randomUUID();
    attemptRef.current = attempt;
    setError(null);
    setCanInstallAgent(false);
    setVpnSignIn(null);
    setVpnUpdateOwner(null);
    setNeedsDaemonRestart(false);
    setPrompt(null);
    setStep("progress");
    try {
      const on_prompt = (next: SshPrompt) => {
        if (attemptRef.current === attempt && !closedRef.current)
          setPrompt(next);
      };
      const remote_info = component_mode
        ? await probeSshHost(candidate, attempt, on_prompt, true)
        : await probeSshHost(candidate, attempt, on_prompt);
      if (attemptRef.current !== attempt || closedRef.current) return;
      setPrompt(null);
      if (expectedIdentity && expectedIdentity.remote_id !== remote_info.remote_id) {
        throw new LocalizedError("ssh_flow.remote_mismatch");
      }
      identityRef.current = remote_info;
      if (component_mode) {
        attemptRef.current = null;
        on_components_complete?.(false);
        onClose();
        return;
      }
      setSaving(true);
      if (onSaveNewHost && candidate.kind === "ssh") {
        attemptRef.current = null;
        await saveNewHost(candidate, remote_info);
        return;
      }
      if (onSaveConnection && candidate.kind === "ssh") {
        if (exportToSshConfig && !initialTarget && candidate.hostname && !candidate.ssh_config_alias &&
          !candidate.gateway_route?.length && !candidate.vpn_connection_id && !suggestions.includes(candidate.destination)) {
          await saveSshConfigHost({
            alias: candidate.destination,
            hostname: candidate.hostname,
            user: candidate.user ?? null,
            port: candidate.port ?? null,
            identity_file: candidate.identity_file ?? null,
          });
          if (attemptRef.current !== attempt || closedRef.current) return;
        }
        await onSaveConnection(candidate, draftGatewaysRef.current, remote_info);
        if (attemptRef.current !== attempt || closedRef.current) return;
        onConnectionChange?.(candidate, "connected");
        uncommittedTargetRef.current = null;
        attemptRef.current = null;
        onClose();
        return;
      }
      const recovered = await onVerified?.(candidate, remote_info);
      if (attemptRef.current !== attempt || closedRef.current) return;
      onConnectionChange?.(recovered ?? candidate, "connected");
      if (complex && !target && candidate.kind === "ssh") {
        if (!onSaveRoutedHost) throw new LocalizedError("ssh_flow.routed_save_unavailable");
        await onSaveRoutedHost(candidate, draftGatewaysRef.current, remote_info);
        if (closedRef.current) return;
        uncommittedTargetRef.current = null;
        onClose();
      } else if (recovered || target) {
        uncommittedTargetRef.current = null;
        onConnected?.(recovered ?? candidate);
        onClose("connected");
      } else if (configuredRef.current && candidate.kind === "ssh") {
        if (!(await onActivateHost?.(candidate.destination, remote_info)))
          throw new LocalizedError("ssh_flow.already_active");
        if (closedRef.current) return;
        uncommittedTargetRef.current = null;
        onClose();
      } else {
        setStep("storage");
      }
      attemptRef.current = null;
    } catch (failure) {
      if (attemptRef.current !== attempt || closedRef.current) return;
      attemptRef.current = null;
      setPrompt(null);
      const code = errorCode(failure);
      setVpnSignIn(vpnSignInRecovery(candidate, failure));
      const vpn_owner = remoteVpnUpdateOwner(candidate, failure);
      setVpnUpdateOwner(!windows_client && vpn_owner?.target.remote_platform !== "windows" ? vpn_owner : null);
      const update = code === "ctl_agent_identity_unsupported" || code === "ctl_agent_update_required" || code === "protocol_version_mismatch";
      const windows_target = candidate.kind === "ssh" && candidate.remote_platform === "windows";
      const can_manage = !windows_client && !windows_target;
      const still_incompatible = code === "protocol_version_mismatch" && componentsUpdatedRef.current !== null
        && sameSshEndpoint(candidate, componentsUpdatedRef.current);
      const restart = can_manage && still_incompatible;
      const windows_setup = windows_target && !component_mode && !still_incompatible
        && (code === "windows_remote_agent_setup_required" || update);
      const detail = windows_setup && code === "windows_remote_agent_setup_required"
        ? message("ssh_flow.windows_default_shell")
        : connectionFailure(failure);
      setError(detail);
      onConnectionChange?.(candidate, "error", detail);
      setNeedsUpdate(update);
      setNeedsDaemonRestart(restart);
      setCanInstallAgent(windows_setup || (can_manage && !restart && (component_mode !== undefined || update || code === "ctl_agent_not_found")));
      if (restart) await checkRestart(candidate);
      else setStep("retry");
    } finally {
      if (!closedRef.current) setSaving(false);
    }
  }

  function connectionFailure(failure: unknown) {
    if (errorCode(failure) === "ssh_proxy_closed" && candidateRef.current?.kind === "ssh" && hasVpnRoute(candidateRef.current)) {
      return message("ssh_flow.vpn_proxy_closed");
    }
    if (errorCode(failure) === "ssh_host_key_failed") {
      return message("ssh_flow.host_key_failed", { detail: localizedErrorText(failure) });
    }
    // Older agents included a browser URL. Only the native command may read a fresh one.
    return errorCode(failure) === "remote_vpn_sign_in_required"
      ? message("ssh_flow.remote_vpn_login_required") : localizedErrorText(failure);
  }

  function installAgent(candidate: ConnectionTarget, reconnect_candidate = candidate) {
    cancelAttempt();
    setError(null);
    setPendingUpdate({ target: candidate, reconnect_candidate });
  }

  async function checkRestart(candidate: ConnectionTarget) {
    const attempt = crypto.randomUUID();
    attemptRef.current = attempt;
    setStep("progress");
    try {
      await checkRemoteCtmuxRestart(candidate, attempt, (next) => {
        if (attemptRef.current === attempt && !closedRef.current) setPrompt(next);
      });
      if (attemptRef.current !== attempt || closedRef.current) return;
      setStep("restart_confirm");
    } catch (failure) {
      if (attemptRef.current !== attempt || closedRef.current) return;
      setNeedsDaemonRestart(false);
      setError(connectionFailure(failure));
      setVpnSignIn(vpnSignInRecovery(candidate, failure));
      setStep("retry");
    } finally {
      if (attemptRef.current === attempt) {
        attemptRef.current = null;
        setPrompt(null);
      }
    }
  }

  async function restartDaemon(candidate: ConnectionTarget) {
    if (restartingRef.current) return;
    restartingRef.current = true;
    cancelAttempt();
    const attempt = crypto.randomUUID();
    attemptRef.current = attempt;
    setError(null);
    setPrompt(null);
    setStep("restarting");
    onConnectionChange?.(candidate, "connecting");
    try {
      await restartRemoteCtmux(candidate, attempt, (next) => {
        if (attemptRef.current === attempt && !closedRef.current) setPrompt(next);
      });
      if (attemptRef.current !== attempt || closedRef.current) return;
      attemptRef.current = null;
      await connect(candidate);
    } catch (failure) {
      if (attemptRef.current !== attempt || closedRef.current) return;
      attemptRef.current = null;
      setPrompt(null);
      const detail = connectionFailure(failure);
      setError(detail);
      setVpnSignIn(vpnSignInRecovery(candidate, failure));
      onConnectionChange?.(candidate, "error", detail);
      setStep("retry");
    } finally {
      restartingRef.current = false;
    }
  }

  function connectDefinition(next = definition) {
    const selected = selectedProviderTargetRef.current;
    // A VPN can disconnect or change addresses while the account and key
    // prompts are open. Only refresh from the originally selected profile.
    let currentDevice: TailscaleDevice | undefined;
    if (selected?.vpn_connection_id) {
      if (discoveryLoading) {
        setPendingDiscovery({ kind: "connect" });
        return;
      }
      currentDevice = availableTailscaleDevices.find((device) =>
        device.node_id === selected.tailscale_node_id && device.vpn_connection_id === selected.vpn_connection_id);
      if (!currentDevice) {
        setError(message(missingDevice));
        return;
      }
    }
    const candidate = selected
      ? { ...selected, ...(currentDevice ? tailscaleTarget(currentDevice) : {}) }
      : onSaveNewHost && configuredRef.current
        ? configuredSshTarget(address)
        : appLocalSshTarget(next);
    if (candidate && (selected || onSaveNewHost && configuredRef.current) && next.identity_file) {
      candidate.identity_file = next.identity_file;
    }
    if (candidate) {
      try {
        void connect(resolveSshGateways({
          ...candidate,
          ...(remote_platform ? { remote_platform } : {}),
          ...(vpnConnectionId ? { vpn_connection_id: vpnConnectionId, use_ssh_config_master: false } : {}),
          ...(gatewayRoute.length ? { gateway_route: gatewayRoute } : {}),
        }, draftGatewaysRef.current, hosts));
      } catch (failure) {
        setError(localizedErrorText(failure));
      }
    }
  }

  function selectedRouteChoice(): string {
    if (vpnConnectionId) return `vpn:${vpnConnectionId}`;
    if (!gatewayRoute.length) return "direct";
    if (gatewayRoute.length !== 1) return "custom_route";
    const step = gatewayRoute[0];
    if ("gateway_id" in step) return `gateway:${step.gateway_id}`;
    if ("host_id" in step) return `host:${JSON.stringify([step.host_id, step.method_id])}`;
    return "custom_route";
  }

  async function saveNewHost(candidate: SshConnectionTarget, remote_info: RemoteIdentity) {
    setSaving(true);
    setError(null);
    try {
      if (draftGatewaysRef.current.some((gateway) => !originalGatewayIds.current.includes(gateway.gateway_id))) {
        await onSaveNewHost?.(hostName, candidate, remote_info, draftGatewaysRef.current);
      } else await onSaveNewHost?.(hostName, candidate, remote_info);
      if (!closedRef.current) onClose();
    } catch (failure) {
      if (!closedRef.current) {
        setError(localizedErrorText(failure));
        setStep("save_retry");
      }
    } finally {
      if (!closedRef.current) setSaving(false);
    }
  }

  function routedHostCandidate(): SshConnectionTarget {
    return {
      ...routedHostSettings(),
      ...(editing_host_id ? { host_id: editing_host_id } : {}),
      ...(sshConfigMaster !== undefined ? { use_ssh_config_master: sshConfigMaster } : {}),
    };
  }

  function routedHostSettings(): SshConnectionTarget {
    const source = initialTarget ?? selectedProviderTargetRef.current;
    const destination = address.trim();
    const alias = hostAlias.trim();
    const identity_file = hostIdentityFile.trim();
    if (identity_file && /[\x00-\x1f\x7f]/u.test(identity_file)) {
      throw new LocalizedError("ssh_flow.invalid_identity_path");
    }
    if (!destination) {
      if (!preferred_endpoint) throw new LocalizedError("ssh_flow.ssh_endpoint_required");
      if (preferred_endpoint.unavailable) {
        throw new LocalizedError("ssh_flow.unavailable_endpoint", { detail: preferred_endpoint.unavailable });
      }
      const { vpn_connection_id: _vpn, gateway_route: _route, ...endpoint } = connectionSettings(preferred_endpoint);
      const candidate = { ...endpoint, ...connectionMethodOptions(preferred_endpoint) };
      if (alias && alias !== candidate.destination) {
        if (candidate.ssh_config_alias && !candidate.hostname) {
          throw new LocalizedError("ssh_flow.keep_alias");
        }
        if (!/^[a-zA-Z0-9_.:-]+$/u.test(alias) || alias.startsWith("-")) {
          throw new LocalizedError("ssh_flow.invalid_name");
        }
        candidate.hostname ??= candidate.destination;
        candidate.destination = alias;
        delete candidate.ssh_config_alias;
      }
      if (identity_file) candidate.identity_file = identity_file;
      return { ...candidate, ...(remote_platform ? { remote_platform } : {}) };
    }
    const parsed = parseHostAddress(destination);
    const unchangedAlias = source && !source.hostname && destination === source.destination;
    const enteredAlias = parsed?.hostname ?? destination;
    const configAlias = !source?.tailscale_node_id &&
      (source?.ssh_config_alias === enteredAlias ||
        !unchangedAlias && suggestions.includes(enteredAlias)) ? enteredAlias : null;
    if (configAlias || unchangedAlias) {
      const selectedAlias = configAlias ?? destination;
      if (alias && alias !== selectedAlias) {
        throw new LocalizedError("ssh_flow.keep_alias");
      }
      const target = configAlias ? configuredSshTarget(configAlias) : {
        kind: "ssh" as const,
        destination,
        ...(source?.ssh_config_alias ? { ssh_config_alias: source.ssh_config_alias } : {}),
      };
      if (!target) throw new LocalizedError("ssh_flow.invalid_config_host");
      const sameAlias = source && !source.hostname && selectedAlias === source.destination;
      return {
        ...target,
        ...(remote_platform ? { remote_platform } : {}),
        ...(sameAlias
          ? { user: source.user, port: source.port,
            ...(source.tailscale_node_id ? { tailscale_node_id: source.tailscale_node_id } : {}) }
          : {}),
        ...(parsed?.user ? { user: parsed.user } : {}),
        ...(parsed?.port ? { port: parsed.port } : {}),
        ...(identity_file ? { identity_file } : {}),
      };
    }
    if (!parsed) {
      throw new LocalizedError("ssh_flow.invalid_destination");
    }
    const name = alias || parsed.hostname;
    if (!/^[a-zA-Z0-9_.:-]+$/u.test(name) || name.startsWith("-")) {
      throw new LocalizedError("ssh_flow.invalid_name");
    }
    const target = appLocalSshTarget({
      alias: name,
      hostname: parsed.hostname,
      user: parsed.user,
      port: parsed.port,
      identity_file: identity_file || null,
    });
    if (!target) throw new LocalizedError("ssh_flow.invalid_host_settings");
    if (source?.tailscale_node_id && parsed.hostname === (source.hostname ?? source.destination)) {
      target.tailscale_node_id = source.tailscale_node_id;
    }
    if (source?.ssh_config_alias === name && parsed.hostname === source.hostname) {
      target.ssh_config_alias = source.ssh_config_alias;
    }
    return { ...target, ...(remote_platform ? { remote_platform } : {}) };
  }

  function answer(value: string) {
    const attempt = attemptRef.current;
    if (!attempt || !prompt) return;
    const promptId = prompt.prompt_id;
    const response = prompt.kind === "confirm" ? "yes" : value;
    setPrompt(null);
    void respondSshPrompt(attempt, promptId, response).catch((failure) => {
      if (attemptRef.current === attempt) {
        cancelAttempt();
        setError(localizedErrorText(failure));
        if (candidateRef.current) onConnectionChange?.(candidateRef.current, "error", localizedErrorText(failure));
        setStep("retry");
      }
    });
  }

  async function save(storage: SshHostStorage) {
    setSaving(true);
    setError(null);
    try {
      if (!identityRef.current) throw new LocalizedError("ssh_flow.connect_first");
      if (!onSaveHost) throw new LocalizedError("ssh_flow.save_unavailable");
      await onSaveHost(definition, storage, identityRef.current);
      uncommittedTargetRef.current = null;
      if (!closedRef.current) onClose();
    } catch (failure) {
      if (!closedRef.current) setError(localizedErrorText(failure));
    } finally {
      if (!closedRef.current) setSaving(false);
    }
  }

  // A refresh can overtake a click or the last SSH prompt. Resume just that
  // action against the latest catalog, including any address change.
  const resumeDiscovery = useEffectEvent(() => {
    if (!pendingDiscovery || closedRef.current) return;
    setPendingDiscovery(null);
    if (pendingDiscovery.kind === "select") void submit(pendingDiscovery.choice);
    else connectDefinition();
  });
  useEffect(() => {
    if (pendingDiscovery && !discoveryLoading) resumeDiscovery();
  }, [pendingDiscovery, discoveryLoading]);

  if (pendingDiscovery) {
    return <QuickInput key="discovery" title={t("ssh_flow.add_host")}
      mode={{ kind: "progress", message: t("target.tailscale_checking") }}
      onSubmit={() => {}} onCancel={close} onBack={() => setPendingDiscovery(null)} />;
  }

  if (prompt)
    return (
      <QuickInput
        key={prompt.prompt_id}
        title={promptTitle(prompt, locale)}
        description={prompt.message}
        warning={promptWarning(prompt, locale)}
        mode={promptMode(prompt, locale)}
        onSubmit={answer}
        onCancel={close}
      />
    );

  if (step === "route") {
    let route_settings: SshConnectionTarget | null = null;
    let defaultSshConfigMaster = false;
    try {
      route_settings = routedHostSettings();
      defaultSshConfigMaster = route_settings.use_ssh_config_master ?? Boolean(route_settings.ssh_config_alias);
    }
    catch { /* Incomplete address entry has no provider default yet. */ }
    return (
      <GatewayRouteDialog
        title={editingConnection ? initialTarget ? t("ssh_flow.edit_method") : t("ssh_flow.add_method") : undefined}
        submitLabel={editingConnection ? t("ssh_flow.verify_save") : undefined}
        target={{ kind: "ssh", host_id: editing_host_id ?? initialTarget?.host_id, destination: route_settings?.destination || address.trim() || preferred_endpoint?.destination || t("ssh_flow.new_host"), remote_platform, gateway_route: gatewayRoute, vpn_connection_id: vpnConnectionId }}
        vpn_connections={vpn_connections}
        vpn_statuses={vpn_statuses}
        vpn_observation={vpn_observation}
        vpn_loading={vpn_loading}
        vpn_error={vpn_error}
        gateways={draftGateways}
        hosts={hosts}
        targets={[]}
        hostSetup={{
          address,
          default_address: preferred_endpoint ? targetAddress(preferred_endpoint) : undefined,
          default_alias: !address.trim() ? preferred_endpoint?.destination : undefined,
          default_identity_file: !address.trim() ? preferred_endpoint?.identity_file : undefined,
          alias: hostAlias,
          identity_file: hostIdentityFile,
          remote_platform,
          suggestions,
          warning,
          identity_files: editingConnection ? identityFiles.identity_files : undefined,
          identity_loading: editingConnection && identityFiles.loading,
          identity_warning: editingConnection ? identityFiles.warnings.map(formatText).join("\n") : undefined,
          ssh_config_master: windows_client || remote_platform === "windows" ? undefined : {
            checked: sshConfigMaster ?? defaultSshConfigMaster,
            onChange: setSshConfigMaster,
          },
          export_to_ssh_config: editingConnection && !initialTarget ? {
            checked: exportToSshConfig,
            allowed: Boolean(route_settings?.hostname) && !route_settings?.ssh_config_alias &&
              !suggestions.includes(route_settings?.destination ?? ""),
            onChange: setExportToSshConfig,
          } : undefined,
          onAddressChange: setAddress,
          onAliasChange: setHostAlias,
          onIdentityFileChange: setHostIdentityFile,
          onRemotePlatformChange: setRemotePlatform,
        }}
        readonlyExisting
        readonlyGatewayIds={originalGatewayIds.current}
        requireGateway={!editingConnection}
        closeLabel={t("ssh_flow.cancel")}
        onSave={async (nextGateways, nextRoute, vpn_connection_id) => {
          const candidate: SshConnectionTarget = {
            ...routedHostCandidate(), gateway_route: nextRoute,
            ...(vpn_connection_id ? { vpn_connection_id, use_ssh_config_master: false } : {}),
          };
          if (candidate.tailscale_node_id) {
            const device = tailscaleDevices.find((item) => item.node_id === candidate.tailscale_node_id);
            if (device?.vpn_connection_id && device.vpn_connection_id !== localVpnConnectionId(candidate)) {
              throw new LocalizedError("ssh_flow.require_managed_vpn", { name: device.vpn_name ?? device.vpn_connection_id });
            }
            if (!device && initialTarget?.unavailable) {
              throw new LocalizedError("ssh_flow.unavailable_endpoint", { detail: initialTarget.unavailable });
            }
          }
          draftGatewaysRef.current = nextGateways;
          setDraftGateways(nextGateways);
          setGatewayRoute(nextRoute);
          setVpnConnectionId(vpn_connection_id);
          void connect(resolveSshGateways(candidate, nextGateways, hosts));
        }}
        onClose={close}
      />
    );
  }

  let title = t("ssh_flow.add_host");
  let description: string | undefined;
  let mode: QuickInputMode;
  let onBack: (() => void) | undefined;
  const back = (previous: Step) => () => {
    setError(null);
    setStep(previous);
  };
  const managedVpn = selectedProviderTargetRef.current?.vpn_connection_id;
  const managedVpnName = managedVpn && (
    vpn_connections.find((connection) => connection.connection_id === managedVpn)?.name ??
    tailscaleDevices.find((device) => device.vpn_connection_id === managedVpn)?.vpn_name ?? managedVpn
  );
  switch (step) {
    case "host":
      title = t("ssh_flow.add_host_step");
      description =
        t("ssh_flow.add_host_description") +
        (warning ? `\n${warning}` : "");
      mode = {
        kind: "input",
        label: t("ssh_flow.ssh_host"),
        placeholder: "ctmux@127.0.0.1:2222",
        initial_value: address,
        additional_field: onSaveNewHost ? <SshRemotePlatformSelect value={remote_platform} onChange={setRemotePlatform} className="quick-input-ssh-platform" /> : undefined,
        suggestions: suggestions.length || availableTailscaleDevices.length || discoveryLoading
          ? {
              label: t("ssh_flow.found_hosts"),
              items: [
                ...suggestions.map((host) => ({
                  id: `ssh-config:${host}`,
                  label: host,
                  group: t("host_group.virtual_ssh"),
                })),
                ...availableTailscaleDevices.map((device) => ({
                  id: `tailscale:${device.node_id}`,
                  label: device.name,
                  detail: tailscaleDeviceDetail(device, locale),
                  group: t("host_group.virtual_tailscale"),
                })),
              ],
              loading: discoveryLoading,
              loading_message: t("ssh_flow.discovering"),
              empty_message: t("ssh_flow.enter_hostname"),
              no_match_message:
                t("ssh_flow.no_matching_hosts"),
            }
          : undefined,
      };
      break;
    case "name":
      title = selectedProviderTargetRef.current && !managedVpn ? t("ssh_flow.host_name_five") : t("ssh_flow.host_name_four");
      mode = {
        kind: "input",
        label: onSaveNewHost ? t("ssh_flow.host_name") : t("ssh_flow.name_alias"),
        initial_value: onSaveNewHost ? hostName : definition.alias,
      };
      onBack = back("host");
      break;
    case "ssh_user":
      title = target ? t("ssh_flow.ssh_user") : managedVpn ? t("ssh_flow.ssh_user_four") : t("ssh_flow.ssh_user_step");
      description = t("ssh_flow.tailscale_account") +
        (managedVpnName ? ` ${t("ssh_flow.managed_vpn", { name: managedVpnName })}` : "") +
        (target ? ` ${t("ssh_flow.save_account")}` : "");
      mode = {
        kind: "input",
        label: t("ssh_flow.ssh_user"),
        placeholder: t("ssh_flow.ssh_default"),
        initial_value: target && candidateRef.current?.kind === "ssh" ? candidateRef.current.user ?? "" : definition.user ?? "",
        submit_label: target ? t("ssh_flow.connect") : t("ssh_prompt.continue"),
      };
      if (!target) onBack = back("name");
      break;
    case "connect_through":
      title = selectedProviderTargetRef.current ? t("ssh_flow.through_five") : t("ssh_flow.through_four");
      description = t("ssh_flow.through_description") +
        (vpn_loading ? `\n${t("ssh_flow.loading_vpn")}` : "") +
        (vpn_error ? `\n${t("ssh_flow.vpn_error", { detail: vpn_error })}` : "");
      mode = {
        kind: "pick",
        initial_choice_id: selectedRouteChoice(),
        choices: [
          { id: "direct", label: t("ssh_flow.direct"), detail: t("ssh_flow.direct_description") },
          ...(onSaveNewHost ? [{ id: "custom_route", label: t("ssh_flow.build_route"), detail: t("ssh_flow.build_route_description") }] : []),
          ...(onSaveNewHost ? vpn_connections.map((connection) => ({
            id: `vpn:${connection.connection_id}`,
            label: connection.name,
            detail: t("ssh_flow.vpn_detail", { detail: vpnRouteDetail(connection, vpn_statuses, locale, vpn_observation) }),
            group: t("ssh_flow.saved_vpns"),
          })) : []),
          ...(onSaveNewHost ? gateways.map((gateway) => ({
            id: `gateway:${gateway.gateway_id}`,
            label: gateway.name,
            detail: gateway.kind === "socks5" ? t("ssh_flow.socks_gateway") : t("ssh_flow.ssh_gateway"),
            group: t("ssh_flow.saved_gateways"),
          })) : []),
          ...(onSaveNewHost ? hosts.filter((host) => !isBuiltinHost(host) && (!host.source || host.source === "saved"))
            .flatMap((host) => host.connection_methods.map((method) => ({
              id: `host:${JSON.stringify([host.host_id, method.method_id])}`,
              label: host.name,
              detail: t("ssh_flow.method_route", { method: method.name, preferred: String(method.method_id === host.preferred_method_id) }),
              group: t("ssh_flow.saved_hosts"),
            }))) : []),
        ],
      };
      onBack = back(selectedProviderTargetRef.current ? "ssh_user" : "name");
      break;
    case "auth":
      title = selectedProviderTargetRef.current && !managedVpn ? t("ssh_flow.auth_five") : t("ssh_flow.auth_four");
      description = windows_client ? t("ssh_flow.auth_trust")
        : t("ssh_flow.auth_description");
      mode = {
        kind: "pick",
        choices: [
          {
            id: "default",
            label: t("ssh_flow.auth_ssh"),
            detail: t("ssh_flow.auth_ssh_description"),
          },
          {
            id: "identity",
            label: t("ssh_flow.auth_identity"),
            detail: t("ssh_flow.auth_identity_description"),
          },
          ...(windows_client ? [] : [{
            id: "password",
            label: t("ssh_flow.auth_password"),
            detail: t("ssh_flow.auth_password_description"),
          }]),
        ],
      };
      onBack = back(managedVpn ? "ssh_user" : "connect_through");
      break;
    case "identity":
      title = t("ssh_flow.auth_identity");
      description =
        t("ssh_flow.identity_path_help");
      mode = {
        kind: "input",
        label: t("ssh_flow.auth_identity"),
        initial_value: definition.identity_file ?? "",
        placeholder: "~/.ssh/id_ed25519",
        suggestions: {
          label: t("ssh_flow.identity_group"),
          items: identityFiles.identity_files.map((file) => ({
            id: file.path,
            label: file.display_path,
          })),
          loading: identityFiles.loading,
          loading_message: t("ssh_flow.identity_loading"),
          empty_message:
            t("ssh_flow.identity_empty"),
          no_match_message:
            t("ssh_flow.identity_no_match"),
          warning: identityFiles.warnings.map(formatText).join("\n") || undefined,
        },
      };
      onBack = back("auth");
      break;
    case "storage":
      title = t("ssh_flow.save_host");
      description = t("ssh_flow.save_host_description");
      mode = saving
        ? { kind: "progress", message: t("ssh_flow.saving_host") }
        : {
            kind: "pick",
            choices: [
              {
                id: "ssh_config",
                label: t("ssh_flow.openssh_config"),
                detail: t("ssh_flow.openssh_config_description"),
              },
              {
                id: "local_storage",
                label: t("ssh_flow.app_only"),
                detail: t("ssh_flow.app_only_description"),
              },
            ],
          };
      if (!saving) onBack = back("auth");
      break;
    case "save_retry":
      title = t("ssh_flow.save_failed");
      description = t("ssh_flow.save_failed_description");
      mode = saving
        ? { kind: "progress", message: t("ssh_flow.saving_host") }
        : { kind: "pick", choices: [{ id: "save", label: t("ssh_flow.retry_save") }] };
      break;
    case "update":
    case "reconnect":
    case "retry":
      title = step === "update"
        ? t("ssh_flow.update_remote")
        : step === "retry"
          ? t("ssh_flow.connect_failed")
          : t("ssh_flow.connect_host");
      description = vpn_sign_in?.kind === "remote"
        ? t("ssh_flow.remote_vpn_retry", { host: vpn_sign_in.owner.name })
        : vpn_sign_in?.kind === "route_hint"
        ? t("ssh_flow.remote_vpn_sign_in")
        : vpn_sign_in?.kind === "local"
        ? t("ssh_flow.tailscale_sign_in")
        : vpn_update_owner
        ? t("ssh_flow.vpn_update", { host: vpn_update_owner.name })
        : needsDaemonRestart
          ? t("ssh_flow.incompatible_running")
          : (step === "retry" || step === "update") && canInstallAgent
            ? (needsUpdate
              ? t("ssh_flow.update_remote_description")
              : t("ssh_flow.install_remote_description"))
            : needsUpdate && candidateRef.current?.kind === "ssh" && candidateRef.current.remote_platform === "windows"
              ? t("ssh_flow.update_windows")
              : step === "retry" && retry_method ? undefined
                : windows_client ? t("ssh_flow.trusted_keys")
                  : t("ssh_flow.ssh_prompts");
      if (step === "retry" && retry_method) {
        description = [retry_method.label, description].filter(Boolean).join("\n");
      }
      mode = opening_vpn_sign_in ? { kind: "progress", message: t("ssh_flow.opening_sign_in") } : {
        kind: "pick",
        choices: [
          ...(vpn_update_owner ? [{ id: "update_vpn_host", label: t("ssh_flow.update_on_host", { host: vpn_update_owner.name }),
            detail: t("ssh_flow.install_on_vpn_host") }] : []),
          ...(vpn_sign_in && vpn_sign_in.kind !== "route_hint" ? [{ id: "vpn_sign_in",
            label: vpn_sign_in.kind === "remote" ? t("ssh_flow.sign_in_on", { host: vpn_sign_in.owner.name }) : t("ssh_flow.sign_in"),
          }] : []),
          ...((step === "retry" || step === "update") && canInstallAgent
            ? [
                {
                  id: "install_agent",
                  label: needsUpdate ? t("ssh_flow.update_remote") : t("ssh_flow.install_remote"),
                  detail: t("ssh_flow.install_bundle"),
                },
              ]
            : []),
          ...(needsDaemonRestart ? [{ id: "restart_ctmux", label: t("ssh_flow.restart_remote") }] : []),
          ...(step === "update" ? [] : [{
            id: "retry",
            label: component_mode ? t("ssh_flow.check_host") : t(step === "retry" ? "ssh_flow.retry" : "ssh_flow.connect"),
          }]),
          ...(step === "retry" && retry_method ? [{ id: "change_method", label: t("host_connect.change_method") }] : []),
        ],
      };
      if (target && needsSshUser) onBack = back("ssh_user");
      else if (!target) onBack = back(complex || editingConnection ? "route" : configuredRef.current && !onSaveNewHost ? "host" : "auth");
      break;
    case "restart_confirm":
      title = t("ssh_flow.restart_confirm");
      description = t("ssh_flow.restart_warning");
      mode = { kind: "confirm", confirm_label: t("ssh_flow.restart"), destructive: true };
      break;
    case "restarting":
      title = t("ssh_flow.restarting");
      description = t("ssh_flow.restarting_description");
      mode = { kind: "progress" };
      break;
    case "progress":
      title = component_mode ? t("ssh_flow.checking") : t("ssh_flow.connecting");
      description = candidateRef.current?.kind === "ssh" && hasVpnRoute(candidateRef.current)
        ? t("ssh_flow.connecting_vpn_description")
        : t("ssh_flow.connecting_description");
      mode = { kind: "progress" };
  }

  async function submit(value: string) {
    setError(null);
    if (step === "host") {
      const selectedDevice = availableTailscaleDevices.find((device) => value === `tailscale:${device.node_id}`);
      if (selectedDevice) {
        const candidate = tailscaleTarget(selectedDevice);
        if (candidate.unavailable) {
          setError(candidate.unavailable);
          return;
        }
        selectedProviderTargetRef.current = candidate;
        // A previous choice in this dialog must not override the discovery route.
        setVpnConnectionId(undefined);
        setGatewayRoute([]);
        configuredRef.current = false;
        candidateRef.current = candidate;
        setAddress(candidate.destination);
        setHostName(selectedDevice.name);
        setDefinition({
          alias: candidate.destination,
          hostname: candidate.hostname ?? candidate.destination,
          user: candidate.user ?? null,
          port: candidate.port ?? null,
          identity_file: candidate.identity_file ?? null,
        });
        setStep("name");
        return;
      }
      if (value.startsWith("tailscale:")) {
        if (discoveryLoading) setPendingDiscovery({ kind: "select", choice: value });
        else setError(message(missingDevice));
        return;
      }
      const selectedAlias = value.startsWith("ssh-config:")
        ? value.slice("ssh-config:".length)
        : onSaveNewHost && suggestions.includes(value.trim()) ? value.trim() : null;
      if (selectedAlias) {
        const candidate = configuredSshTarget(selectedAlias);
        if (candidate) {
          selectedProviderTargetRef.current = null;
          configuredRef.current = true;
          candidateRef.current = candidate;
          if (onSaveNewHost) {
            setAddress(selectedAlias);
            setHostName(selectedAlias);
            setDefinition({ alias: selectedAlias, hostname: "", user: null, port: null, identity_file: null });
            setStep("name");
          } else {
            void connect(candidate);
          }
        }
        return;
      }
      const parsed = parseHostAddress(value);
      if (!parsed) {
        setError(
          message("ssh_flow.invalid_destination"),
        );
        return;
      }
      configuredRef.current = false;
      selectedProviderTargetRef.current = null;
      setAddress(value);
      setHostName(parsed.hostname);
      setDefinition({ ...parsed, alias: parsed.hostname, identity_file: null });
      setStep("name");
    } else if (step === "name") {
      const alias = value.trim();
      if (onSaveNewHost) {
        if (!alias || /[\x00-\x1f\x7f-\x9f]/u.test(alias)) {
          setError(message("ssh_flow.invalid_host_name"));
          return;
        }
        setHostName(alias);
      } else if (!/^[a-zA-Z0-9_.:-]+$/u.test(alias) || alias.startsWith("-")) {
        setError(message("ssh_flow.invalid_name"));
        return;
      } else {
        setDefinition((current) => ({ ...current, alias }));
      }
      setStep(selectedProviderTargetRef.current ? "ssh_user" : "connect_through");
    } else if (step === "ssh_user") {
      const user = value.trim();
      if (user && !/^[a-zA-Z0-9_.-]+$/u.test(user)) {
        setError(message("ssh_flow.invalid_ssh_user"));
        return;
      }
      const selected = target ? candidateRef.current : selectedProviderTargetRef.current;
      if (selected?.kind !== "ssh") return;
      const { user: _previousUser, ...candidate } = selected;
      const next = { ...candidate, ...(user ? { user } : {}) };
      if (target) {
        void connect(next);
      } else {
        selectedProviderTargetRef.current = next;
        setDefinition((current) => ({ ...current, user: user || null }));
        setStep(next.vpn_connection_id ? "auth" : "connect_through");
      }
    } else if (step === "connect_through") {
      if (value === "custom_route") {
        const selected = selectedProviderTargetRef.current;
        if (selected) {
          setAddress(targetAddress(selected));
          setHostAlias(selected.hostname ? selected.destination : "");
          setHostIdentityFile(selected.identity_file ?? "");
        }
        setStep("route");
        return;
      }
      const vpn = vpn_connections.find((connection) => value === `vpn:${connection.connection_id}`);
      const gateway = gateways.find((item) => value === `gateway:${item.gateway_id}`);
      const host_step = hosts.flatMap((host) => host.connection_methods.map((method) => ({ host, method })))
        .find(({ host, method }) => value === `host:${JSON.stringify([host.host_id, method.method_id])}`);
      if (value !== "direct" && !vpn && !gateway && !host_step) {
        setError(message("ssh_flow.unavailable_route"));
        return;
      }
      if (host_step) {
        const next: SshGatewayRouteStep[] = [{ host_id: host_step.host.host_id, method_id: host_step.method.method_id, mode: "automatic" }];
        try {
          resolveSshGateways({ kind: "ssh", destination: address, gateway_route: next }, gateways, hosts);
          setVpnConnectionId(undefined);
          setGatewayRoute(next);
          setStep("auth");
        } catch (failure) {
          setError(localizedErrorText(failure));
        }
        return;
      }
      setVpnConnectionId(vpn?.connection_id);
      setGatewayRoute(gateway ? [{ gateway_id: gateway.gateway_id, mode: "automatic" }] : []);
      setStep("auth");
    } else if (step === "auth") {
      if (value === "identity") setStep("identity");
      else {
        const next = { ...definition, identity_file: null };
        setDefinition(next);
        connectDefinition(next);
      }
    } else if (step === "identity") {
      const identity_file = value.trim();
      if (!identity_file || /[\x00-\x1f\x7f]/u.test(identity_file)) {
        setError(message("ssh_flow.invalid_private_key"));
        return;
      }
      const next = { ...definition, identity_file };
      setDefinition(next);
      connectDefinition(next);
    } else if (step === "storage") {
      if (!saving && (value === "ssh_config" || value === "local_storage"))
        void save(value);
    } else if (step === "save_retry") {
      if (!saving && value === "save" && candidateRef.current?.kind === "ssh" && identityRef.current) {
        void saveNewHost(candidateRef.current, identityRef.current);
      }
    } else if (step === "restart_confirm" && candidateRef.current && value === "confirm") {
      void restartDaemon(candidateRef.current);
    } else if (
      (step === "retry" || step === "update" || step === "reconnect") &&
      candidateRef.current
    ) {
      if (value === "change_method") {
        retry_method?.onChange();
      } else if (value === "vpn_sign_in") {
        if (opening_vpn_sign_in || !vpn_sign_in || vpn_sign_in.kind === "route_hint") return;
        setOpeningVpnSignIn(true);
        try {
          if (vpn_sign_in.kind === "remote") await openVpnSignIn(vpn_sign_in.connection_id, vpn_sign_in.owner.target);
          else await openVpnSignIn(vpn_sign_in.connection_id);
        } catch (failure) {
          if (!closedRef.current) setError(localizedErrorText(failure));
        } finally {
          if (!closedRef.current) setOpeningVpnSignIn(false);
        }
      } else if (value === "update_vpn_host" && vpn_update_owner) {
        void installAgent(vpn_update_owner.target, candidateRef.current);
      } else if (value === "restart_ctmux") setStep("restart_confirm");
      else if (value === "install_agent") void installAgent(candidateRef.current);
      else if (selectedProviderTargetRef.current?.vpn_connection_id) connectDefinition();
      else void connect(candidateRef.current);
    }
  }

  if (pending_update) return <UpdateComponentsDialog targets={[]} context={{ targets: [pending_update.target] }}
    connection_install on_updated={(results, selected) => {
    if (!results.some((result) => result.state === "complete" && sameSshEndpoint(selected[result.host_index], pending_update.target))) return;
    componentsUpdatedRef.current = pending_update.target;
    candidateRef.current = pending_update.reconnect_candidate;
    setNeedsUpdate(false);
    setCanInstallAgent(false);
    setVpnSignIn(null);
    setVpnUpdateOwner(null);
    if (component_mode) on_components_complete?.(true);
  }} on_close={() => {
    setPendingUpdate(null);
    if (component_mode && componentsUpdatedRef.current) onClose();
    else setStep("reconnect");
  }} />;

  return (
    <QuickInput
      key={`${step}:${saving}`}
      title={title}
      description={description}
      mode={mode}
      error={error === null ? null : formatText(error)}
      onSubmit={submit}
      onCancel={step === "restart_confirm" ? () => setStep("retry") : close}
      cancel_label={step === "restart_confirm" ? t("ssh_flow.not_now") : undefined}
      onBack={onBack}
    />
  );
}

function targetAddress(target: SshConnectionTarget): string {
  if (!target.hostname) return target.destination;
  const hostname = target.hostname.includes(":") ? `[${target.hostname}]` : target.hostname;
  return `${target.user ? `${target.user}@` : ""}${hostname}${target.port ? `:${target.port}` : ""}`;
}
