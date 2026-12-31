import { type DisplayText } from "../../features/i18n/messages";
import { useLocale } from "../../features/i18n/LocaleContext";
import { useEffect, useRef, useState } from "react";
import { directoryDraftKey, isLocalWslFolder, type ShellFolderSources } from "../../features/sessions/shellFolders";
import { ShellDirectoryPicker, type DirectoryDraft } from "./ShellDirectoryPicker";
import { QuickInput } from "../commands/QuickInput";
import { ConnectHostFlow } from "./ConnectHostFlow";
import { HostPicker, type HostSelection } from "./HostPicker";
import {
  LOCAL_TARGET,
  isWindowsClient,
  targetKey,
  targetLabel,
} from "../../features/targets/targets";
import { localizedErrorText } from "../../lib/errors";
import type { ConnectionTarget, HostConnectionChange, RemoteIdentity, WindowsShell, WorkspaceHost, WorkspaceSshGateway } from "../../lib/types";

interface NewShellFlowProps {
  targets: readonly ConnectionTarget[];
  folders?: ShellFolderSources;
  initial_target?: ConnectionTarget;
  initial_directory?: string;
  hosts?: readonly WorkspaceHost[];
  gateways?: readonly WorkspaceSshGateway[];
  discoveryMessage?: string | null;
  onConnectionChange?: HostConnectionChange;
  onVerifyHost(
    target: ConnectionTarget,
    remote_info: RemoteIdentity,
  ): Promise<ConnectionTarget | null>;
  /** Resolve once created, even if subsequent persistence/attachment needs recovery. */
  onCreate(
    target: ConnectionTarget,
    working_directory: string | null,
    shell?: WindowsShell,
  ): Promise<void>;
  onClose(outcome: "cancelled" | "created"): void;
}

type ShellStep =
  | { kind: "host"; previous?: HostSelection }
  | { kind: "directory"; choice: HostSelection };

/** Collect inputs without contacting any host until the final submission. */
export function NewShellFlow({
  targets,
  folders,
  initial_target,
  initial_directory,
  hosts,
  gateways,
  discoveryMessage,
  onConnectionChange,
  onVerifyHost,
  onCreate,
  onClose,
}: NewShellFlowProps) {
  const { t, locale, formatText } = useLocale();
  const [step, setStep] = useState<ShellStep>(() => initial_target
    ? { kind: "directory", choice: { target_key: targetKey(initial_target), query: "" } }
    : { kind: "host" });
  // Local is always first, regardless of the active tab or stored host order.
  const choices = [
    targets.find((target) => target.kind === "local") ?? LOCAL_TARGET,
    ...targets.filter((target) => target.kind === "local_wsl"),
    ...targets.filter((target) => target.kind === "ssh"),
  ];
  const target = step.kind === "directory"
    ? choices.find((candidate) => targetKey(candidate) === step.choice.target_key)
    : undefined;

  const [drafts, setDrafts] = useState(() => {
    const initial = new Map<string, DirectoryDraft>();
    // The host list can change between the menu action and the dialog mounting.
    if (initial_target && initial_directory) {
      initial.set(directoryDraftKey(initial_target), { value: initial_directory, from_folder: true });
    }
    return initial;
  });
  const [shell, setShell] = useState<WindowsShell>(() =>
    initial_target && initial_directory && isLocalWslFolder(initial_target, initial_directory) ? "wsl" : "cmd");
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<DisplayText | null>(null);
  const [connecting, setConnecting] = useState<ConnectionTarget | null>(null);
  const pendingDirectoryRef = useRef<{ working_directory: string | null } | null>(null);
  const busyRef = useRef(false);
  const closedRef = useRef(false);
  useEffect(() => {
    closedRef.current = false;
    return () => {
      closedRef.current = true;
      pendingDirectoryRef.current = null;
    };
  }, []);

  function close() {
    if (busyRef.current || closedRef.current) return;
    closedRef.current = true;
    onClose("cancelled");
  }

  function submit(working_directory: string | null) {
    if (!target || busyRef.current || closedRef.current) return;
    busyRef.current = true;
    setError(null);
    if (target.kind === "ssh") {
      pendingDirectoryRef.current = { working_directory };
      setConnecting(target);
    } else {
      void create(target, working_directory);
    }
  }

  async function create(verified: ConnectionTarget, working_directory: string | null) {
    setCreating(true);
    try {
      if (verified.kind === "local" && isWindowsClient()) {
        await onCreate(verified, working_directory, shell);
      } else {
        await onCreate(verified, working_directory);
      }
      if (!closedRef.current) {
        closedRef.current = true;
        onClose("created");
      }
    } catch (failure) {
      if (!closedRef.current) setError(localizedErrorText(failure));
    } finally {
      busyRef.current = false;
      if (!closedRef.current) setCreating(false);
    }
  }

  if (connecting) {
    return (
      <ConnectHostFlow
        suggestions={[]}
        warning={null}
        target={connecting}
        expectedIdentity={connecting.kind === "ssh" ? connecting.remote_info : undefined}
        method_query={step.kind === "directory" ? step.choice.method_query : undefined}
        host={connecting.kind === "ssh" ? hosts?.find((host) => host.host_id === connecting.host_id) : undefined}
        gateways={gateways}
        hosts={hosts}
        onConnectionChange={onConnectionChange}
        onVerified={onVerifyHost}
        onConnected={(verified) => {
          const pending = pendingDirectoryRef.current;
          if (!pending || closedRef.current) return;
          // Consume the request before SshHostFlow's success-close callback.
          pendingDirectoryRef.current = null;
          setConnecting(null);
          void create(verified, pending.working_directory);
        }}
        onClose={() => {
          if (!pendingDirectoryRef.current || closedRef.current) return;
          pendingDirectoryRef.current = null;
          busyRef.current = false;
          setConnecting(null);
        }}
      />
    );
  }

  if (creating) {
    return (
      <QuickInput
        key="creating"
        title={t("new_shell.in_progress")}
        description={t("new_shell.in_progress_hint")}
        mode={{
          kind: "progress",
          message: t("new_shell.creating", { host: target ? targetLabel(target, locale) : t("new_shell.selected_host") }),
        }}
        cancel_disabled
        onSubmit={() => {}}
        onCancel={close}
      />
    );
  }

  if (step.kind === "host") {
    return (
      <HostPicker
        key="host"
        title={t("new_shell.pick_host")}
        description={`${t("new_shell.pick_host_hint")}${discoveryMessage ? `\n${discoveryMessage}` : ""}`}
        previous={step.previous}
        targets={choices}
        hosts={hosts}
        local_label={t("new_shell.local")}
        onSelect={(choice) => {
          if (closedRef.current) return;
          setError(null);
          setStep({ kind: "directory", choice });
        }}
        onCancel={close}
      />
    );
  }

  if (!target) {
    // Rediscovery must not advance the dialog while the user is choosing again.
    setStep({ kind: "host", previous: step.choice });
    return null;
  }
  const draft_key = directoryDraftKey(target);
  return <ShellDirectoryPicker key={draft_key} target={target} folders={folders}
    shell={target.kind === "local" && isWindowsClient() ? shell : undefined}
    onShellChange={(value) => { setShell(value); setError(null); }}
    draft={drafts.get(draft_key)} error={error ? formatText(error) : null}
    onChange={(draft) => {
      if (draft.from_folder && isLocalWslFolder(target, draft.value)) setShell("wsl");
      setDrafts((previous) => new Map(previous).set(draft_key, draft));
      setError(null);
    }}
    onSubmit={submit}
    onBack={() => {
      if (busyRef.current) return;
      setStep({ kind: "host", previous: step.choice });
      setError(null);
    }}
    onCancel={close}
  />;
}
