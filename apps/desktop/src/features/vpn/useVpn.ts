import { listen } from "@tauri-apps/api/event";
import { message, type DisplayText } from "../i18n/messages";
import { useCallback, useEffect, useRef, useState } from "react";
import { errorCode, errorMessage, localizedErrorText } from "../../lib/errors";
import { connectVpn, deleteVpnConnection, loadVpnConnections, openVpnSignIn, saveVpnConnection, saveVpnEnrollment, stopVpn, vpnStatus } from "../../lib/tauri";
import type { VpnActionResult, VpnConnection, VpnConnectionInput, VpnConnectionsSnapshot, VpnProvider, VpnSnapshot, VpnStatus } from "../../lib/types";
import { vpnNeedsSignIn, vpnRuntimeId, vpnRouteReady, vpnUnavailable } from "./status";
import { useNotificationEnvironment } from "../notifications/NotificationContext";
import { onWindowFocus } from "../window/windowActivity";

export const VPN_STATUS_INTERVAL_MS = 5_000;
const idle_interval_ms = 30_000;
const transition_interval_ms = 2_000;

export interface VpnEditor {
  editor_id: number;
  connection: VpnConnection | null;
  expected_revision: string | null;
}

export interface VpnAction {
  kind: "connect" | "stop";
  connection_id: string | null;
}

interface PendingRefresh {
  generation: number;
  pending: Promise<void>;
}

export interface VpnController {
  connections: readonly VpnConnection[];
  revision: string | null;
  catalog_loaded: boolean;
  catalog_loading: boolean;
  catalog_error: string | null;
  statuses: readonly VpnStatus[];
  supports_multiple: boolean;
  supported_providers: readonly VpnProvider[];
  supports_tailscale_enrollment: boolean;
  enrollment_connection_id: string | null;
  signing_in_ids: ReadonlySet<string>;
  status_loaded: boolean;
  status_loading: boolean;
  status_stale: boolean;
  status_error: string | null;
  discovery_warnings: readonly string[];
  last_checked_at: number | null;
  actions: ReadonlyMap<string, VpnAction>;
  action_errors: ReadonlyMap<string, string>;
  uncertain_ids: ReadonlySet<string>;
  profile_busy: boolean;
  deleting_id: string | null;
  editor: VpnEditor | null;
  editor_error: DisplayText | null;
  editor_saving: boolean;
  refresh(): Promise<void>;
  connect(connection_id: string): Promise<void>;
  stop(vpn_id: string): Promise<void>;
  signIn(vpn_id: string): Promise<void>;
  addConnection(): void;
  editConnection(connection: VpnConnection): void;
  closeEditor(): void;
  saveConnection(connection: VpnConnectionInput): Promise<boolean>;
  saveEnrollment(enrollment_id: string, name: string): Promise<boolean>;
  setEnrollmentConnectionId(connection_id: string | null): void;
  deleteConnection(connection_id: string): Promise<void>;
}

/** Observe ctld while the workspace is ready. Component lifetime never owns or stops VPNs. */
export function useVpn(enabled: boolean, panel_visible = true): VpnController {
  const notifications = useNotificationEnvironment()?.store;
  const [catalog, setCatalog] = useState<VpnConnectionsSnapshot>({ revision: null, connections: [] });
  const [catalog_loaded, setCatalogLoaded] = useState(false);
  const [catalog_loading, setCatalogLoading] = useState(false);
  const [catalog_error, setCatalogError] = useState<string | null>(null);
  const [statuses, setStatuses] = useState<VpnStatus[]>([]);
  const [supports_multiple, setSupportsMultiple] = useState(false);
  const [supported_providers, setSupportedProviders] = useState<readonly VpnProvider[]>(["openconnect"]);
  const [supports_tailscale_enrollment, setSupportsTailscaleEnrollment] = useState(false);
  const [enrollment_connection_id, setEnrollmentConnectionIdState] = useState<string | null>(null);
  const [signing_in_ids, setSigningInIds] = useState<ReadonlySet<string>>(new Set());
  const [status_loaded, setStatusLoaded] = useState(false);
  const [status_loading, setStatusLoading] = useState(false);
  const [status_stale, setStatusStale] = useState(false);
  const [status_error, setStatusError] = useState<string | null>(null);
  const [discovery_warnings, setDiscoveryWarnings] = useState<readonly string[]>([]);
  const [last_checked_at, setLastCheckedAt] = useState<number | null>(null);
  const [actions, setActions] = useState<ReadonlyMap<string, VpnAction>>(new Map());
  const [action_errors, setActionErrors] = useState<ReadonlyMap<string, string>>(new Map());
  const [uncertain_ids, setUncertainIds] = useState<ReadonlySet<string>>(new Set());
  const [profile_busy, setProfileBusy] = useState(false);
  const [deleting_id, setDeletingId] = useState<string | null>(null);
  const [editor, setEditor] = useState<VpnEditor | null>(null);
  const [editor_error, setEditorError] = useState<DisplayText | null>(null);
  const [editor_saving, setEditorSaving] = useState(false);
  const mounted = useRef(false);
  const lifetime = useRef(0);
  const catalog_ref = useRef(catalog);
  const catalog_loaded_ref = useRef(false);
  const catalog_generation = useRef(0);
  const catalog_request = useRef<PendingRefresh | null>(null);
  const statuses_ref = useRef(new Map<string, VpnStatus>());
  const supports_multiple_ref = useRef(false);
  const supported_providers_ref = useRef<readonly VpnProvider[]>(["openconnect"]);
  const signing_in_ref = useRef(new Set<string>());
  const sign_in_failed_ids = useRef(new Set<string>());
  const status_loaded_ref = useRef(false);
  const status_stale_ref = useRef(false);
  const discovery_warnings_ref = useRef<readonly string[]>([]);
  const status_generation = useRef(0);
  const status_request = useRef<PendingRefresh | null>(null);
  const last_observation = useRef<string | null>(null);
  const last_displayed_minute = useRef<number | null>(null);
  const actions_ref = useRef(new Map<string, VpnAction>());
  const action_errors_ref = useRef(new Map<string, string>());
  const uncertain_ids_ref = useRef(new Set<string>());
  const runtime_generations = useRef(new Map<string, number>());
  const failed_actions = useRef(new Map<string, VpnAction & { generation: number }>());
  const profile_busy_ref = useRef(false);
  const editor_ref = useRef<VpnEditor | null>(null);
  const editor_generation = useRef(0);
  const enrollment_connection_id_ref = useRef<string | null>(null);
  const observed_active = useRef(new Map<string, VpnStatus>());
  const degraded_runtimes = useRef(new Set<string>());

  const publishCatalog = useCallback((next: VpnConnectionsSnapshot) => {
    catalog_ref.current = next;
    catalog_loaded_ref.current = true;
    if (!mounted.current) return;
    setCatalog(next);
    setCatalogLoaded(true);
    setCatalogError(null);
  }, []);

  const publishRuntimes = useCallback((next: Map<string, VpnStatus>) => {
    statuses_ref.current = next;
    if (mounted.current) setStatuses([...next.values()]);
  }, []);

  const publishRuntime = useCallback((vpn_id: string, next: VpnStatus | undefined) => {
    last_observation.current = null;
    const updated = new Map(statuses_ref.current);
    updated.delete(vpn_id);
    if (next && next.state !== "stopped") updated.set(vpnRuntimeId(next), next);
    publishRuntimes(updated);
  }, [publishRuntimes]);

  const refreshCatalog = useCallback(async () => {
    if (!mounted.current || profile_busy_ref.current) return;
    if (catalog_request.current?.generation === catalog_generation.current) return catalog_request.current.pending;
    const generation = ++catalog_generation.current;
    setCatalogLoading(true);
    const pending = (async () => {
      try {
        const next = await loadVpnConnections();
        if (mounted.current && generation === catalog_generation.current) publishCatalog(next);
      } catch (failure) {
        if (mounted.current && generation === catalog_generation.current) setCatalogError(errorMessage(failure));
      } finally {
        if (mounted.current && generation === catalog_generation.current) setCatalogLoading(false);
        if (catalog_request.current?.generation === generation) catalog_request.current = null;
      }
    })();
    catalog_request.current = { generation, pending };
    return pending;
  }, [publishCatalog]);

  const refreshStatus = useCallback(async (poll: "manual" | "panel" | "background" = "manual", supplied?: VpnSnapshot) => {
    if (!mounted.current) return;
    if (status_request.current?.generation === status_generation.current) return status_request.current.pending;
    const generation = ++status_generation.current;
    const observed_generations = new Map(runtime_generations.current);
    if (poll === "manual") setStatusLoading(true);
    const pending = (async () => {
      try {
        const snapshot = await (supplied ?? vpnStatus());
        if (!mounted.current || generation !== status_generation.current) return;
        // A periodic check must not invalidate the entire terminal workbench when
        // the daemon returns the same small, metadata-only snapshot.
        const now = Date.now();
        const minute = Math.floor(now / 60_000);
        const observation = JSON.stringify(snapshot);
        const unchanged = observation === last_observation.current;
        if (!unchanged || poll === "manual" || (poll === "panel" && minute !== last_displayed_minute.current)) {
          last_displayed_minute.current = minute;
          setLastCheckedAt(now);
        }
        if (unchanged) return;
        // A pending action may have masked part of this response.
        last_observation.current = actions_ref.current.size ? null : observation;
        const warnings = snapshot.discovery_warnings ?? [];
        const next = new Map(snapshot.connections.filter((status) => status.state !== "stopped").map((status) => [vpnRuntimeId(status), status]));
        for (const [vpn_id, status] of next) {
          if (vpnUnavailable(status)) uncertain_ids_ref.current.add(vpn_id);
        }
        if (warnings.length > 0) {
          // An unavailable container engine cannot prove a previously seen VPN disappeared.
          for (const [vpn_id, previous] of statuses_ref.current) {
            if (!next.has(vpn_id)) {
              next.set(vpn_id, previous);
              uncertain_ids_ref.current.add(vpn_id);
            }
          }
        }
        // A whole-daemon observation must not undo newer or pending work on an individual VPN.
        for (const [vpn_id, current_generation] of runtime_generations.current) {
          if (observed_generations.get(vpn_id) !== current_generation || actions_ref.current.has(vpn_id)) {
            const current = statuses_ref.current.get(vpn_id);
            if (current) next.set(vpn_id, current);
            else next.delete(vpn_id);
            continue;
          }
          const failure = failed_actions.current.get(vpn_id);
          const observed = next.get(vpn_id);
          if (!vpnUnavailable(observed) && (!warnings.length || snapshot.connections.some((status) => vpnRuntimeId(status) === vpn_id))) uncertain_ids_ref.current.delete(vpn_id);
          if (failure?.generation === current_generation && (
            (failure.kind === "stop" && ((!observed && !warnings.length) || observed?.locally_connected === false)) ||
            (failure.kind === "connect" && observed && vpnRouteReady(observed) && observed.locally_connected !== false && observed.connection_id === failure.connection_id)
          )) {
            failed_actions.current.delete(vpn_id);
            action_errors_ref.current.delete(vpn_id);
          }
        }
        for (const vpn_id of uncertain_ids_ref.current) {
          if (!actions_ref.current.has(vpn_id) && !failed_actions.current.has(vpn_id) &&
            !vpnUnavailable(next.get(vpn_id)) &&
            (!warnings.length || snapshot.connections.some((status) => vpnRuntimeId(status) === vpn_id))) uncertain_ids_ref.current.delete(vpn_id);
        }
        for (const vpn_id of sign_in_failed_ids.current) {
          if (!vpnNeedsSignIn(next.get(vpn_id))) {
            sign_in_failed_ids.current.delete(vpn_id);
            action_errors_ref.current.delete(vpn_id);
          }
        }
        // A failed or incomplete observation cannot establish that a VPN stopped.
        for (const [vpn_id, previous] of observed_active.current) {
          if (previous.connection_id && previous.connection_id === enrollment_connection_id_ref.current) continue;
          if (actions_ref.current.has(vpn_id) ||
            observed_generations.get(vpn_id) !== runtime_generations.current.get(vpn_id)) continue;
          const observed = snapshot.connections.find((status) => vpnRuntimeId(status) === vpn_id);
          if (vpnUnavailable(observed) || !observed && warnings.length > 0) continue;
          if (observed?.state === "connected") continue;
          if (observed?.locally_connected === false || observed?.state === "stopping") {
            observed_active.current.delete(vpn_id);
            continue;
          }
          observed_active.current.delete(vpn_id);
          if (degraded_runtimes.current.has(vpn_id)) continue;
          degraded_runtimes.current.add(vpn_id);
          const name = catalog_ref.current.connections.find((connection) => connection.connection_id === previous.connection_id)?.name ?? message("vpn.connection");
          const error = observed?.message;
          const feedback = error
            ? message("vpn.unexpected_disconnect_diagnostic", { name, error })
            : message("vpn.unexpected_disconnect_detail", { name });
          notifications?.report(`vpn:runtime:${vpn_id}`, {
            severity: "warning", title: message("vpn.unexpected_disconnect"), source: message("vpn.source"),
            message: feedback,
          });
        }
        for (const [vpn_id, observed] of next) {
          // Releasing our heartbeat leaves a container visible until its last
          // owner expires. Its eventual removal is not a connection failure.
          if (observed.locally_connected === false) {
            observed_active.current.delete(vpn_id);
            continue;
          }
          if (!vpnRouteReady(observed) ||
            (observed.connection_id && observed.connection_id === enrollment_connection_id_ref.current) ||
            actions_ref.current.has(vpn_id)) continue;
          observed_active.current.set(vpn_id, observed);
          if (degraded_runtimes.current.delete(vpn_id)) notifications?.resolve(`vpn:runtime:${vpn_id}`);
        }
        publishRuntimes(next);
        supports_multiple_ref.current = snapshot.supports_multiple;
        supported_providers_ref.current = snapshot.supported_providers ?? ["openconnect"];
        setSupportedProviders(supported_providers_ref.current);
        setSupportsTailscaleEnrollment(snapshot.supports_tailscale_enrollment === true);
        status_loaded_ref.current = true;
        status_stale_ref.current = false;
        discovery_warnings_ref.current = warnings;
        setSupportsMultiple(snapshot.supports_multiple);
        setStatusLoaded(true);
        setStatusStale(false);
        setStatusError(null);
        setDiscoveryWarnings(warnings);
        setActionErrors(new Map(action_errors_ref.current));
        setUncertainIds(new Set(uncertain_ids_ref.current));
      } catch (failure) {
        if (mounted.current && generation === status_generation.current) {
          last_observation.current = null;
          status_stale_ref.current = true;
          setStatusStale(true);
          setStatusError(errorMessage(failure));
        }
      } finally {
        if (poll === "manual" && mounted.current && generation === status_generation.current) setStatusLoading(false);
        if (status_request.current?.generation === generation) status_request.current = null;
      }
    })();
    status_request.current = { generation, pending };
    return pending;
  }, [notifications, publishRuntimes]);

  const setEnrollmentConnectionId = useCallback((connection_id: string | null) => {
    const previous = enrollment_connection_id_ref.current;
    if (previous !== connection_id) last_observation.current = null;
    enrollment_connection_id_ref.current = connection_id;
    if (previous && previous !== connection_id && !catalog_ref.current.connections.some((connection) => connection.connection_id === previous)) {
      observed_active.current.delete(previous);
      // Enrollment reports this change only after native cancellation succeeds.
      // Remove the discarded runtime before revealing synthetic items, and fence
      // any whole-daemon observation that still contains the canceled draft.
      status_generation.current += 1;
      publishRuntime(previous, undefined);
      void refreshStatus();
    }
    setEnrollmentConnectionIdState(connection_id);
  }, [publishRuntime, refreshStatus]);

  const refresh = useCallback(async () => {
    await Promise.all([refreshCatalog(), refreshStatus()]);
  }, [refreshCatalog, refreshStatus]);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      lifetime.current += 1;
      catalog_generation.current += 1;
      status_generation.current += 1;
    };
  }, []);

  useEffect(() => {
    if (!enabled) return;
    // Host restores can complete together. Ignore any poll that started
    // before the last change, then reconcile the burst with one fresh read.
    let disposed = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let stop: (() => void) | undefined;
    void listen("vpn-runtime-changed", () => {
      if (disposed) return;
      status_generation.current += 1;
      if (status_request.current) setStatusLoading(false);
      clearTimeout(timer);
      timer = setTimeout(() => void refreshStatus("background"), 80);
    }).then((unlisten) => {
      if (disposed) unlisten();
      else stop = unlisten;
    }).catch(() => { /* Periodic reconciliation remains available. */ });
    return () => {
      disposed = true;
      clearTimeout(timer);
      stop?.();
    };
  }, [enabled, refreshStatus]);

  const was_visible = useRef(false);
  useEffect(() => {
    if (!enabled) return;
    void refresh();
    const unsubscribe = onWindowFocus(refresh, { also_on_show: true });
    return unsubscribe;
  }, [enabled, refresh]);

  useEffect(() => {
    if (enabled && panel_visible && !was_visible.current) void refresh();
    was_visible.current = panel_visible;
  }, [enabled, panel_visible, refresh]);

  const transitioning = statuses.some((status) =>
    (status.state === "starting" || status.state === "stopping") &&
    (!enrollment_connection_id || status.connection_id !== enrollment_connection_id) && !status.status_unavailable && !vpnNeedsSignIn(status));
  const interval = transitioning ? transition_interval_ms
    : panel_visible || statuses.length > 0 || actions.size > 0 ? VPN_STATUS_INTERVAL_MS : idle_interval_ms;
  useEffect(() => {
    if (!enabled) return;
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") void refreshStatus(panel_visible ? "panel" : "background");
    }, interval);
    return () => window.clearInterval(timer);
  }, [enabled, interval, panel_visible, refreshStatus]);

  const profileLocked = useCallback((connection_id: string) =>
    !status_loaded_ref.current || !supports_multiple_ref.current || status_stale_ref.current ||
    !supported_providers_ref.current.includes(catalog_ref.current.connections.find((item) => item.connection_id === connection_id)?.provider ?? "openconnect") ||
    discovery_warnings_ref.current.length > 0 ||
    uncertain_ids_ref.current.has(connection_id) ||
    [...statuses_ref.current.values()].some((status) => status.connection_id === connection_id) ||
    [...actions_ref.current.values()].some((action) => action.connection_id === connection_id), []);

  const runAction = useCallback(async (vpn_id: string, action: VpnAction, optimistic: VpnStatus, operation: () => Promise<VpnActionResult>) => {
    const initial_observation = status_generation.current;
    let reconciliation: VpnSnapshot | undefined;
    const generation = (runtime_generations.current.get(vpn_id) ?? 0) + 1;
    const started_lifetime = lifetime.current;
    runtime_generations.current.set(vpn_id, generation);
    const previous = statuses_ref.current.get(vpn_id);
    if (action.kind === "stop") observed_active.current.delete(vpn_id);
    actions_ref.current.set(vpn_id, action);
    action_errors_ref.current.delete(vpn_id);
    sign_in_failed_ids.current.delete(vpn_id);
    uncertain_ids_ref.current.delete(vpn_id);
    failed_actions.current.delete(vpn_id);
    setActions(new Map(actions_ref.current));
    setActionErrors(new Map(action_errors_ref.current));
    setUncertainIds(new Set(uncertain_ids_ref.current));
    publishRuntime(vpn_id, optimistic);
    const current = () => mounted.current && started_lifetime === lifetime.current && runtime_generations.current.get(vpn_id) === generation;
    try {
      const { snapshot, ...next } = await operation();
      if (current()) {
        // Reuse only an uncontested observation. A concurrent action or poll
        // might already have fresher information about another profile.
        if (initial_observation === status_generation.current && actions_ref.current.size === 1) {
          reconciliation = snapshot;
        }
        publishRuntime(vpn_id, next);
        if (next.status_unavailable) {
          uncertain_ids_ref.current.add(vpnRuntimeId(next));
          setUncertainIds(new Set(uncertain_ids_ref.current));
        }
      }
    } catch (failure) {
      if (current()) {
        publishRuntime(vpn_id, previous);
        failed_actions.current.set(vpn_id, { ...action, generation });
        action_errors_ref.current.set(vpn_id, errorMessage(failure));
        uncertain_ids_ref.current.add(vpn_id);
        setActionErrors(new Map(action_errors_ref.current));
        setUncertainIds(new Set(uncertain_ids_ref.current));
      }
    } finally {
      if (current()) {
        // Fence observations that began before this result, including polls during this action.
        const completed_generation = generation + 1;
        runtime_generations.current.set(vpn_id, completed_generation);
        const failure = failed_actions.current.get(vpn_id);
        if (failure) failure.generation = completed_generation;
        actions_ref.current.delete(vpn_id);
        setActions(new Map(actions_ref.current));
        status_generation.current += 1;
        last_observation.current = null;
        void refreshStatus("manual", reconciliation);
      }
    }
  }, [publishRuntime, refreshStatus]);

  const signIn = useCallback(async (vpn_id: string) => {
    const status = statuses_ref.current.get(vpn_id);
    if (!mounted.current || status_stale_ref.current || signing_in_ref.current.has(vpn_id) ||
      status?.locally_connected === false || uncertain_ids_ref.current.has(vpn_id) ||
      actions_ref.current.get(vpn_id)?.kind === "stop" || !vpnNeedsSignIn(status)) return;
    const generation = runtime_generations.current.get(vpn_id);
    const started_lifetime = lifetime.current;
    signing_in_ref.current.add(vpn_id);
    action_errors_ref.current.delete(vpn_id);
    sign_in_failed_ids.current.delete(vpn_id);
    setSigningInIds(new Set(signing_in_ref.current));
    setActionErrors(new Map(action_errors_ref.current));
    try {
      // The native command reloads the runtime and validates its URL before opening the browser.
      await openVpnSignIn(vpn_id);
    } catch (failure) {
      if (mounted.current && started_lifetime === lifetime.current && runtime_generations.current.get(vpn_id) === generation) {
        sign_in_failed_ids.current.add(vpn_id);
        action_errors_ref.current.set(vpn_id, errorMessage(failure));
        setActionErrors(new Map(action_errors_ref.current));
      }
    } finally {
      signing_in_ref.current.delete(vpn_id);
      if (mounted.current && started_lifetime === lifetime.current) setSigningInIds(new Set(signing_in_ref.current));
    }
  }, []);

  const connect = useCallback(async (connection_id: string) => {
    if (!mounted.current || !status_loaded_ref.current || status_stale_ref.current) return;
    const existing = [...statuses_ref.current.values()].find((status) => status.connection_id === connection_id);
    const vpn_id = existing ? vpnRuntimeId(existing) : connection_id;
    if (uncertain_ids_ref.current.has(vpn_id) || actions_ref.current.has(vpn_id) ||
      [...actions_ref.current.values()].some((action) => action.connection_id === connection_id) ||
      (existing && existing.locally_connected !== false)) return;
    if (!supports_multiple_ref.current && (statuses_ref.current.size > 0 || actions_ref.current.size > 0 || uncertain_ids_ref.current.size > 0)) return;
    const connection = catalog_ref.current.connections.find((item) => item.connection_id === connection_id);
    if (!connection || !supported_providers_ref.current.includes(connection.provider ?? "openconnect")) return;
    await runAction(vpn_id, { kind: "connect", connection_id }, existing ?? {
      vpn_id: connection_id, connection_id, state: "starting", running: false,
      provider: connection.provider ?? "openconnect",
      ...(connection.provider === "tailscale" ? { hostname: connection.hostname }
        : connection.provider === "openvpn" ? {} : { vpn_url: connection.url, username: connection.username }),
      endpoint: null, container_name: null,
    }, () => connectVpn(connection_id));
    if (connection.provider === "tailscale" && vpnNeedsSignIn(statuses_ref.current.get(vpn_id))) await signIn(vpn_id);
  }, [runAction, signIn]);

  const stop = useCallback(async (vpn_id: string) => {
    if (!mounted.current || !supports_multiple_ref.current || actions_ref.current.get(vpn_id)?.kind === "stop") return;
    const previous = statuses_ref.current.get(vpn_id);
    if (previous?.locally_connected === false && actions_ref.current.get(vpn_id)?.kind !== "connect") return;
    if (!previous && !uncertain_ids_ref.current.has(vpn_id)) return;
    const connection_id = previous?.connection_id ?? (catalog_ref.current.connections.some((connection) => connection.connection_id === vpn_id) ? vpn_id : null);
    await runAction(vpn_id, { kind: "stop", connection_id }, previous?.shared_container ? previous : {
      endpoint: null, container_name: null, ...previous, connection_id, vpn_id, state: "stopping", running: false,
    }, () => stopVpn(vpn_id));
  }, [runAction]);

  const addConnection = useCallback(() => {
    if (profile_busy_ref.current || !catalog_loaded_ref.current) return;
    const next: VpnEditor = {
      editor_id: ++editor_generation.current,
      connection: null,
      expected_revision: catalog_ref.current.revision,
    };
    editor_ref.current = next;
    setEditor(next);
    setEditorError(null);
  }, []);

  const editConnection = useCallback((connection: VpnConnection) => {
    if (profile_busy_ref.current) return;
    if (profileLocked(connection.connection_id)) {
      if (editor_ref.current) setEditorError(message("vpn.refresh_before_edit"));
      return;
    }
    const current = catalog_ref.current.connections.find((item) => item.connection_id === connection.connection_id);
    if (!current) return;
    const next: VpnEditor = {
      editor_id: ++editor_generation.current,
      connection: current,
      expected_revision: catalog_ref.current.revision,
    };
    editor_ref.current = next;
    setEditor(next);
    setEditorError(null);
  }, [profileLocked]);

  const closeEditor = useCallback(() => {
    if (profile_busy_ref.current) return;
    editor_ref.current = null;
    setEditor(null);
    enrollment_connection_id_ref.current = null;
    setEnrollmentConnectionIdState(null);
    setEditorError(null);
  }, []);

  const saveEditor = useCallback(async (operation: (expected_revision: string | null) => Promise<VpnConnectionsSnapshot>) => {
    const selected = editor_ref.current;
    if (!mounted.current || !selected || profile_busy_ref.current) return false;
    profile_busy_ref.current = true;
    catalog_generation.current += 1;
    setProfileBusy(true);
    setCatalogLoading(false);
    setEditorSaving(true);
    setEditorError(null);
    try {
      // A draft only appends a fresh ID. Use the names just shown on return
      // from browser sign-in, while edits stay pinned to their original data.
      const next = await operation(selected.connection ? selected.expected_revision : catalog_ref.current.revision);
      if (!mounted.current) return true;
      catalog_generation.current += 1;
      publishCatalog(next);
      if (editor_ref.current?.editor_id === selected.editor_id) {
        editor_ref.current = null;
        setEditor(null);
        enrollment_connection_id_ref.current = null;
        setEnrollmentConnectionIdState(null);
      }
      return true;
    } catch (failure) {
      if (mounted.current && editor_ref.current?.editor_id === selected.editor_id) {
        setEditorError(localizedErrorText(failure));
        if (errorCode(failure) === "vpn_connections_conflict") {
          try {
            const latest = await loadVpnConnections();
            if (mounted.current && editor_ref.current?.editor_id === selected.editor_id) {
              catalog_generation.current += 1;
              publishCatalog(latest);
              if (selected.connection) {
                // Never rebase edits onto a different saved profile implicitly.
                const existing = latest.connections.some((item) => item.connection_id === selected.connection?.connection_id);
                setEditorError(message(existing ? "vpn.edit_conflict" : "vpn.edit_missing"));
                return false;
              }
              const updated = { ...selected, expected_revision: latest.revision };
              editor_ref.current = updated;
              setEditor(updated);
              setEditorError(message("vpn.save_conflict"));
            }
          } catch (refresh_failure) {
            if (mounted.current && editor_ref.current?.editor_id === selected.editor_id) setEditorError(localizedErrorText(refresh_failure));
          }
        }
      }
      return false;
    } finally {
      profile_busy_ref.current = false;
      if (mounted.current) {
        setProfileBusy(false);
        setEditorSaving(false);
      }
    }
  }, [publishCatalog]);

  const saveConnection = useCallback(async (connection: VpnConnectionInput) => {
    const editor = editor_ref.current;
    if (!editor) return false;
    if (!editor.connection && connection.provider !== "tailscale") {
      return saveEditor((expected_revision) =>
        saveVpnConnection(expected_revision, { ...connection, connection_id: null }));
    }
    if (editor.connection?.connection_id !== connection.connection_id) return false;
    if (!status_loaded_ref.current || !supports_multiple_ref.current || discovery_warnings_ref.current.length || status_stale_ref.current ||
      !supported_providers_ref.current.includes(connection.provider ?? "openconnect")) {
      setEditorError(message("vpn.refresh_before_edit"));
      return false;
    }
    if (profileLocked(connection.connection_id)) {
      setEditorError(message("vpn.must_disconnect"));
      return false;
    }
    return saveEditor((expected_revision) => saveVpnConnection(expected_revision, connection));
  }, [profileLocked, saveEditor]);

  const saveEnrollment = useCallback(async (enrollment_id: string, name: string) => {
    const generation = status_generation.current;
    let inventory: VpnSnapshot | undefined;
    const saved = await saveEditor(async (expected_revision) => {
      const { snapshot, ...profiles } = await saveVpnEnrollment(enrollment_id, expected_revision, name);
      inventory = snapshot;
      return profiles;
    });
    if (saved && mounted.current) {
      // Sign-in can finish before the next normal poll. Reconcile immediately
      // and fence any observation that predates adoption of this device.
      const uncontested = generation === status_generation.current && !actions_ref.current.size;
      status_generation.current += 1;
      last_observation.current = null;
      void refreshStatus("manual", uncontested ? inventory : undefined);
    }
    return saved;
  }, [refreshStatus, saveEditor]);

  const deleteConnection = useCallback(async (connection_id: string) => {
    if (!mounted.current || profile_busy_ref.current || profileLocked(connection_id)) return;
    profile_busy_ref.current = true;
    const revision = catalog_ref.current.revision;
    catalog_generation.current += 1;
    setProfileBusy(true);
    setCatalogLoading(false);
    setDeletingId(connection_id);
    setCatalogError(null);
    try {
      const next = await deleteVpnConnection(revision, connection_id);
      if (mounted.current) {
        catalog_generation.current += 1;
        publishCatalog(next);
      }
    } catch (failure) {
      if (mounted.current) {
        const name = catalog_ref.current.connections.find((connection) => connection.connection_id === connection_id)?.name ?? message("vpn.connection");
        const error = localizedErrorText(failure);
        notifications?.notify(`vpn:delete:${connection_id}`, {
          severity: "error", title: message("vpn.delete_failed"), source: message("vpn.source"),
          message: message("vpn.named_error", { name, error }),
        });
      }
    } finally {
      profile_busy_ref.current = false;
      if (mounted.current) {
        setProfileBusy(false);
        setDeletingId(null);
      }
    }
  }, [profileLocked, notifications, publishCatalog]);

  return {
    connections: catalog.connections, revision: catalog.revision,
    catalog_loaded, catalog_loading, catalog_error,
    statuses, supports_multiple, supported_providers, supports_tailscale_enrollment, enrollment_connection_id, signing_in_ids, status_loaded, status_loading, status_stale, status_error, discovery_warnings, last_checked_at,
    actions, action_errors, uncertain_ids, profile_busy, deleting_id, editor, editor_error, editor_saving,
    refresh, connect, stop, signIn, addConnection, editConnection, closeEditor, saveConnection, saveEnrollment, setEnrollmentConnectionId, deleteConnection,
  };
}
