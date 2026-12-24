import { LocalizedError, message, type DisplayText } from "../i18n/messages";
import { useLocale } from "../i18n/LocaleContext";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type SetStateAction,
} from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { closeAttachmentWindow, loadHosts, loadWorkspace, listSshConfigHosts, listTailscaleDevices, updateHosts, updateWorkspace } from "../../lib/tauri";
import type { HostCatalogDocument, SessionSummary, SshConfigHost, TailscaleDeviceCatalog, TaskTab, WorkspaceDocument } from "../../lib/types";
import { errorMessage, localizedErrorText } from "../../lib/errors";
import {
  browserStorage,
  clearLegacyRemoteTargets,
  readLegacyRemoteTargets,
} from "../targets/targets";
import { WorkspaceWriter } from "./WorkspaceWriter";
import { addWorkspaceSessions, type SessionImport } from "./sessionImport";
import {
  closeWorkspaceTabs, openWorkspaceSessionTab, openWorkspaceTaskTab, setWorkspaceTabPinned, workspaceTabOrder,
  type ClosedTabPosition, type ClosedWorkspaceTab,
} from "./workspaceTabs";
import { sameSshEndpoint } from "./remoteRecovery";
import { pendingStartupRoutes, resolvedStartupRoutes, type StartupRoutes } from "./startupRoutes";
import {
  emptyWorkspaceView,
  restoreWorkspace,
  withCreatedSession,
  withHostId,
  hostFromTarget,
  hostCatalogDocument,
  refreshHostCatalog,
  workspaceDocument,
  workspaceTabKey,
  type WorkspaceView,
} from "./workspaceModel";

function withoutLastSeen(document: WorkspaceDocument) {
  return {
    ...document,
    sessions: document.sessions.map(({ last_seen_at_ms: _, ...session }) => session),
  };
}

export function useWorkspace() {
  const { t } = useLocale();
  // A language change must not reload or overwrite the open workspace.
  const translate = useRef(t);
  translate.current = t;
  const [view, setView] = useState(emptyWorkspaceView);
  const viewRef = useRef(view);
  const writerRef = useRef<WorkspaceWriter | null>(null);
  const hostWriterRef = useRef<WorkspaceWriter<HostCatalogDocument> | null>(null);
  const savedCatalogRef = useRef<HostCatalogDocument>({ schema_version: 1, hosts: [], ssh_gateways: [] });
  const [sshConfigHosts, setSshConfigHosts] = useState<SshConfigHost[]>([]);
  const [sshConfigWarning, setSshConfigWarning] = useState<string | null>(null);
  const [tailscaleCatalog, setTailscaleCatalog] = useState<Omit<TailscaleDeviceCatalog, "warnings"> & { warnings: DisplayText[] }>({ devices: [], warnings: [], state: "not_installed" });
  const sshConfigHostsRef = useRef<SshConfigHost[]>([]);
  const discoveryGeneration = useRef(0);
  const startup = useRef<{ view: WorkspaceView; aliases: SshConfigHost[]; pending: StartupRoutes } | null>(null);
  const [startupRoutes, setStartupRoutes] = useState<StartupRoutes>(new Map());
  const [discoveryLoading, setDiscoveryLoading] = useState(false);
  const workspaceIdRef = useRef("default");
  const preferenceScope = useRef<string | null>(null);
  const [ready, setReady] = useState(false);
  const pendingWrites = useRef(0);
  const writeQueue = useRef<Promise<void>>(Promise.resolve());
  const [saving, setSaving] = useState(false);
  const [closing, setClosing] = useState(false);
  const closingRef = useRef(false);
  const isClosing = useCallback(() => closingRef.current, []);
  const closeBlockedRef = useRef<() => boolean>(() => false);
  const [load_error, setLoadError] = useState<DisplayText | null>(null);
  const [save_error, setSaveError] = useState<DisplayText | null>(null);
  const [close_error, setCloseError] = useState<DisplayText | null>(null);
  const [close_blocked, setCloseBlocked] = useState(false);
  const [load_attempt, setLoadAttempt] = useState(0);
  const retryLoad = useCallback(() => setLoadAttempt((attempt) => attempt + 1), []);
  const error = load_error ?? save_error ?? close_error ?? (close_blocked ? message("shell.wait_before_close") : null);
  const mounted = useRef(false);

  useEffect(() => {
    mounted.current = true;
    setLoadError(null);
    let cancelled = false;
    void (async () => {
      try {
        const [snapshot, catalog, ssh] = await Promise.all([
          loadWorkspace(),
          loadHosts(),
          listSshConfigHosts().catch((failure: unknown) => ({ hosts: [], warnings: [errorMessage(failure)] })),
        ]);
        if (cancelled) return;
        let restored = restoreWorkspace(snapshot.document, catalog.document, ssh.hosts, [], translate.current("target.tailscale_checking"));
        const writer = new WorkspaceWriter(snapshot, updateWorkspace);
        // Normalize native field order before comparing serialized snapshots.
        let savedCatalog = hostCatalogDocument(restored);
        const hostWriter = new WorkspaceWriter({ ...catalog, document: savedCatalog }, updateHosts);
        if (snapshot.revision === null && !snapshot.isolated_config) {
          const legacy = readLegacyRemoteTargets(browserStorage());
          const additions = legacy.filter((target) => !restored.hosts.some((host) =>
            (!host.source || host.source === "saved") && host.connection_methods.some((method) =>
              sameSshEndpoint(method.target, target))));
          restored = {
            ...restored,
            targets: [...restored.targets, ...additions.map(withHostId)],
          };
          restored.hosts = restored.targets.map((target) => restored.hosts.find((host) =>
            host.host_id === (target.kind === "local" ? "local" : target.host_id)) ?? hostFromTarget(target));
          const imported = hostCatalogDocument(restored);
          if (JSON.stringify(imported) !== JSON.stringify(savedCatalog)) {
            await hostWriter.write(imported);
            savedCatalog = imported;
          }
          if (legacy.length > 0) await writer.write(
            workspaceDocument(restored, snapshot.document.workspace_id),
          );
          if (cancelled) return;
          // Keep the legacy copy until the native migration is durably saved.
          clearLegacyRemoteTargets(browserStorage());
        }
        writerRef.current = writer;
        hostWriterRef.current = hostWriter;
        savedCatalogRef.current = savedCatalog;
        setSshConfigHosts(ssh.hosts);
        sshConfigHostsRef.current = ssh.hosts;
        setSshConfigWarning(ssh.warnings.join("\n") || null);
        workspaceIdRef.current = snapshot.document.workspace_id;
        preferenceScope.current = snapshot.isolated_config ? null : snapshot.document.workspace_id;
        const pending = pendingStartupRoutes(restored);
        startup.current = pending.size ? { view: restored, aliases: ssh.hosts, pending } : null;
        setStartupRoutes(pending);
        viewRef.current = restored;
        setView(restored);
        setReady(true);
      } catch (failure) {
        if (!cancelled) setLoadError(localizedErrorText(failure));
      }
    })();
    return () => {
      cancelled = true;
      mounted.current = false;
    };
  }, [load_attempt]);

  const queueOperation = useCallback((run: (writer: WorkspaceWriter) => Promise<void>, mode: "write" | "background" | "read" = "write"): Promise<void> => {
    const writer = writerRef.current;
    if (!writer) return Promise.reject(new LocalizedError("workspace.not_loaded"));
    if (mode === "write") {
      pendingWrites.current += 1;
      setSaving(true);
    }
    const operation = writeQueue.current
      .catch(() => undefined)
      .then(() => run(writer))
      .then(
        () => {
          if (mode !== "read" && mounted.current) setSaveError(null);
        },
        (failure: unknown) => {
          if (mode !== "read" && mounted.current) setSaveError(localizedErrorText(failure));
          throw failure;
        },
      )
      .finally(() => {
        if (mode === "write") {
          pendingWrites.current -= 1;
          if (mounted.current && pendingWrites.current === 0) setSaving(false);
        }
      });
    writeQueue.current = operation;
    return operation;
  }, []);

  const persistCatalog = useCallback(async (next: WorkspaceView, retry = false) => {
    const document = hostCatalogDocument(next);
    if (JSON.stringify(document) === JSON.stringify(savedCatalogRef.current)) return false;
    const writer = hostWriterRef.current;
    if (!writer) throw new LocalizedError("workspace.hosts_not_loaded");
    await writer.write(document, retry);
    savedCatalogRef.current = document;
    return true;
  }, []);

  const persist = useCallback((retry = false, mode: "write" | "background" = "write"): Promise<void> =>
    queueOperation(async (writer) => {
      await persistCatalog(viewRef.current, retry);
      await writer.write(workspaceDocument(viewRef.current, workspaceIdRef.current), retry);
    }, mode), [queueOperation, persistCatalog]);

  // Publish related fields in one render and queue a single snapshot.
  const commitChange = useCallback((change: (view: WorkspaceView) => WorkspaceView) => {
    if (!mounted.current || !writerRef.current || closingRef.current) return false;
    const next = change(viewRef.current);
    if (next === viewRef.current) return Promise.resolve();
    viewRef.current = next;
    setView(next);
    return persist();
  }, [persist]);

  const importSessions = useCallback((entries: readonly SessionImport[]) =>
    commitChange((view) => addWorkspaceSessions(view, entries)), [commitChange]);

  const rememberSession = useCallback((session: SessionSummary, cwd?: string | null, display?: string) =>
    commitChange((view) => withCreatedSession(view, session, cwd, display)), [commitChange]);

  const commitTabChange = useCallback((change: (view: WorkspaceView) => WorkspaceView): boolean => {
    const write = commitChange(change);
    if (!write) return false;
    void write.catch(() => undefined);
    return true;
  }, [commitChange]);
  const openSessionTab = useCallback((
    session: SessionSummary,
    position?: string | ClosedTabPosition,
    selection?: "activate" | "preserve",
  ) => commitTabChange((view) => openWorkspaceSessionTab(view, session, position, selection)), [commitTabChange]);
  const openTaskTab = useCallback((tab: TaskTab, position?: ClosedTabPosition) =>
    commitTabChange((view) => openWorkspaceTaskTab(view, tab, position)), [commitTabChange]);
  const setTabPinned = useCallback((key: string, pinned: boolean) =>
    commitTabChange((view) => setWorkspaceTabPinned(view, key, pinned)), [commitTabChange]);
  const closeTabs = useCallback((keys: readonly string[], anchor_key?: string, history?: readonly ClosedWorkspaceTab[]) =>
    commitTabChange((view) => closeWorkspaceTabs(view, keys, anchor_key, history)), [commitTabChange]);

  const replaceView = useCallback((replace: (current: WorkspaceView) => WorkspaceView) => {
    if (!writerRef.current || closingRef.current) throw new LocalizedError("workspace.not_available");
    return queueOperation(async (writer) => {
      const proposed = replace(viewRef.current);
      const catalogChanged = await persistCatalog(proposed, true);
      if (!catalogChanged) {
        await writer.write(workspaceDocument(proposed, workspaceIdRef.current), true);
      }
      // The catalog commits independently of workspace observations. Once a
      // host is saved, publish it even if a later workspace autosave fails.
      const committed = replace(viewRef.current);
      viewRef.current = committed;
      if (mounted.current) setView(committed);
      if (catalogChanged) void persist().catch(() => undefined);
    });
  }, [queueOperation, persistCatalog, persist]);

  const refreshDiscovery = useCallback(async (include_ssh: boolean) => {
    const generation = ++discoveryGeneration.current;
    setDiscoveryLoading(true);
    try {
      const [ssh, tailscale] = await Promise.all([
        include_ssh ? listSshConfigHosts().catch((failure: unknown) => ({
          hosts: sshConfigHostsRef.current, warnings: [errorMessage(failure)],
        })) : Promise.resolve(null),
        listTailscaleDevices().catch((failure: unknown) => ({
          devices: [], warnings: [message("workspace.tailscale_discovery", { detail: localizedErrorText(failure) })], state: "error" as const,
        })),
      ]);
      if (!mounted.current || generation !== discoveryGeneration.current) return;
      if (ssh) {
        sshConfigHostsRef.current = ssh.hosts;
        setSshConfigHosts(ssh.hosts);
        setSshConfigWarning(ssh.warnings.join("\n") || null);
      }
      setTailscaleCatalog(tailscale);
      if (!writerRef.current || closingRef.current) return;
      // Keep discovery behind pending catalog commits. Removing an alias while
      // its promotion is saving must not erase the newly saved host.
      await queueOperation(async () => {
        if (generation !== discoveryGeneration.current) return;
        const current = viewRef.current;
        const unavailable = translate.current({
          available: "target.tailscale_missing",
          not_installed: "target.tailscale_not_installed",
          not_running: "target.tailscale_not_running",
          needs_login: "target.tailscale_needs_login",
          error: "target.tailscale_discovery_failed",
        }[tailscale.state]);
        const next = refreshHostCatalog(current, hostCatalogDocument(current), sshConfigHostsRef.current, tailscale.devices, unavailable);
        const initial = startup.current;
        if (initial) {
          // An edit during discovery must not redirect a queued startup action.
          const expected = initial.view.hosts === current.hosts && initial.view.ssh_gateways === current.ssh_gateways &&
            initial.aliases === sshConfigHostsRef.current ? next :
            refreshHostCatalog(initial.view, hostCatalogDocument(initial.view), initial.aliases, tailscale.devices, unavailable);
          setStartupRoutes(resolvedStartupRoutes(initial.pending, expected));
          startup.current = null;
        }
        viewRef.current = next;
        if (mounted.current) setView(next);
      }, "read");
    } catch (failure) {
      if (mounted.current && generation === discoveryGeneration.current) {
        setTailscaleCatalog({ devices: [], warnings: [localizedErrorText(failure)], state: "error" });
        if (startup.current) {
          startup.current = null;
          setStartupRoutes(new Map());
        }
      }
    } finally {
      if (mounted.current && generation === discoveryGeneration.current) setDiscoveryLoading(false);
    }
  }, [queueOperation]);

  const refreshHostDiscovery = useCallback(() => refreshDiscovery(true), [refreshDiscovery]);

  // Optional device discovery must never delay loading local work or saved hosts.
  useEffect(() => {
    if (ready) void refreshDiscovery(false);
  }, [ready, refreshDiscovery]);

  const update = useCallback(
    <K extends keyof WorkspaceView>(
      key: K,
      action: SetStateAction<WorkspaceView[K]>,
    ) => {
      if (!writerRef.current || closingRef.current) return;
      const previous = viewRef.current;
      const value =
        typeof action === "function"
          ? (action as (current: WorkspaceView[K]) => WorkspaceView[K])(
              previous[key],
            )
          : action;
      if (value === previous[key]) return;
      const next = { ...previous, [key]: value };
      if (key === "targets") {
        next.hosts = next.targets.map((target) => {
          const id = target.kind === "local" ? "local" : target.host_id;
          return previous.hosts.find((host) => host.host_id === id) ?? hostFromTarget(target);
        });
      }
      if (key === "tabs" || key === "task_tabs") {
        next.tab_order = workspaceTabOrder(next);
        if (previous.attached_tabs.length || previous.pinned_tab_keys.length) {
          const open = new Set(next.tab_order);
          if (key === "tabs" && previous.attached_tabs.some((tab) => !open.has(workspaceTabKey(tab)))) {
            next.attached_tabs = previous.attached_tabs.filter((tab) => open.has(workspaceTabKey(tab)));
          }
          if (previous.pinned_tab_keys.some((item) => !open.has(item))) {
            next.pinned_tab_keys = previous.pinned_tab_keys.filter((item) => open.has(item));
          }
        }
      }
      viewRef.current = next;
      setView(next);

      const catalogChanged = (next.hosts !== previous.hosts ||
        next.host_colors !== previous.host_colors ||
        next.ssh_gateways !== previous.ssh_gateways) &&
        JSON.stringify(hostCatalogDocument(next)) !== JSON.stringify(hostCatalogDocument(previous));
      let mode: "write" | "background" = "write";
      if (!catalogChanged) {
        const before = workspaceDocument(previous, workspaceIdRef.current);
        const after = workspaceDocument(next, workspaceIdRef.current);
        if (JSON.stringify(before) === JSON.stringify(after)) return;
        // Idle attachment heartbeats advance last-seen time without a workspace edit.
        if (key === "sessions" && JSON.stringify(withoutLastSeen(before)) === JSON.stringify(withoutLastSeen(after))) {
          mode = "background";
        }
      }
      void persist(false, mode).catch(() => undefined);
    },
    [persist],
  );

  // Quit and window close share one save. A Quit during a pending window
  // close includes the previews only if that same save succeeds.
  useEffect(() => {
    if (!ready || !("__TAURI_INTERNALS__" in window)) return;
    let disposed = false;
    let quitAfterSave = false;
    let workspaceSaved = false;
    const requestClose = async (quit: boolean) => {
      if (disposed) return;
      if (closingRef.current) {
        if (!quit || quitAfterSave) return;
        quitAfterSave = true;
        // If detach has started, forward the upgrade now. The native exit
        // handler waits on the same detach operation.
        if (!workspaceSaved) return;
      } else {
        if (closeBlockedRef.current()) {
          setCloseBlocked(true);
          return;
        }
        quitAfterSave = quit;
        workspaceSaved = false;
        setCloseBlocked(false);
        setCloseError(null);
        closingRef.current = true;
        setClosing(true);
      }
      try {
        if (!workspaceSaved) {
          await persist(true);
          workspaceSaved = true;
        }
        await closeAttachmentWindow(quitAfterSave);
      } catch (failure) {
        closingRef.current = false;
        setClosing(false);
        // Failed persistence already owns save_error and its recovery action.
        if (workspaceSaved) setCloseError(message("workspace.close_paused", { detail: localizedErrorText(failure) }));
      }
    };
    const current = getCurrentWindow();
    const registrations = [
      current.onCloseRequested((event) => {
        event.preventDefault();
        return requestClose(false);
      }),
      current.listen("ctmux://quit-requested", () => requestClose(true)),
    ];
    for (const registration of registrations) {
      void registration.catch((failure: unknown) => {
        if (!disposed) setCloseError(message("workspace.close_failed", { detail: localizedErrorText(failure) }));
      });
    }
    return () => {
      disposed = true;
      for (const registration of registrations)
        void registration.then((unlisten) => unlisten(), () => undefined);
    };
  }, [ready, persist]);

  const setTargets = useCallback(
    (action: SetStateAction<WorkspaceView["targets"]>) =>
      update("targets", action),
    [update],
  );
  const setSessions = useCallback(
    (action: SetStateAction<WorkspaceView["sessions"]>) =>
      update("sessions", action),
    [update],
  );
  const setTabs = useCallback(
    (action: SetStateAction<WorkspaceView["tabs"]>) => update("tabs", action),
    [update],
  );
  const setActiveTabKey = useCallback(
    (action: SetStateAction<WorkspaceView["active_tab_key"]>) =>
      update("active_tab_key", action),
    [update],
  );
  const setShellStates = useCallback(
    (action: SetStateAction<WorkspaceView["shell_states"]>) =>
      update("shell_states", action),
    [update],
  );

  return {
    ...view,
    preferenceScope: preferenceScope.current,
    viewRef,
    importSessions,
    rememberSession,
    openSessionTab,
    openTaskTab,
    setTabPinned,
    closeTabs,
    replaceView,
    sshConfigHosts,
    sshConfigWarning,
    tailscaleDevices: tailscaleCatalog.devices,
    tailscaleWarnings: tailscaleCatalog.warnings,
    tailscaleState: tailscaleCatalog.state,
    startupRoutes,
    discoveryLoading,
    refreshHostDiscovery,
    ready,
    saving,
    closing,
    isClosing,
    closeBlockedRef,
    error,
    load_error,
    save_error,
    close_error,
    close_blocked,
    retryLoad,
    persist,
    update,
    setTargets,
    setSessions,
    setTabs,
    setActiveTabKey,
    setShellStates,
  };
}
