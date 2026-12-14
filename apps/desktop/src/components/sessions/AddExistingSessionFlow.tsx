import type { DisplayText } from "../../features/i18n/messages";
import { useLocale } from "../../features/i18n/LocaleContext";
import { useEffect, useState } from "react";
import { QuickInput } from "../commands/QuickInput";
import { ConnectHostFlow } from "./ConnectHostFlow";
import { HostPicker, type HostSelection } from "./HostPicker";
import {
  targetKey,
  targetLabel,
} from "../../features/targets/targets";
import { SessionImportPicker, type ImportActions } from "./SessionImportPicker";
import { listSessions } from "../../lib/tauri";
import { localizedErrorText } from "../../lib/errors";
import type {
  ConnectionTarget,
  RemoteIdentity,
  HostConnectionChange,
  SessionListResponse,
  SessionSummary,
  WorkspaceHost,
  WorkspaceSshGateway,
} from "../../lib/types";

interface AddExistingSessionFlowProps extends ImportActions {
  targets: readonly ConnectionTarget[];
  initial_target?: ConnectionTarget;
  hosts?: readonly WorkspaceHost[];
  gateways?: readonly WorkspaceSshGateway[];
  discoveryMessage?: string | null;
  onConnectionChange?: HostConnectionChange;
  known: readonly SessionSummary[];
  onVerifyHost(
    target: ConnectionTarget,
    remote_info: RemoteIdentity,
  ): Promise<ConnectionTarget | null>;
}

/** Enumeration is confined to this explicit, single-host import flow. */
export function AddExistingSessionFlow(props: AddExistingSessionFlowProps) {
  const { t } = useLocale();
  function resolveTarget(choice: HostSelection) {
    return props.targets.find((candidate) => targetKey(candidate) === choice.target_key) ?? null;
  }
  // Resolve the launch host once. A later refresh must not start discovery.
  const [initial] = useState<HostSelection | undefined>(() => props.initial_target &&
    { target_key: targetKey(props.initial_target), query: "" });
  const [target, setTarget] = useState(() => initial ? resolveTarget(initial) : null);
  const [connectedTarget, setConnectedTarget] = useState<ConnectionTarget | null>(null);
  const [retryMethodId, setRetryMethodId] = useState<string | undefined>();
  const [previous, setPrevious] = useState<HostSelection>();
  function chooseHost() {
    setConnectedTarget(null);
    setTarget(null);
    setRetryMethodId(undefined);
  }
  if (target?.kind === "ssh" && !connectedTarget) {
    return (
      <ConnectHostFlow
        suggestions={[]}
        warning={null}
        target={target}
        expectedIdentity={target.remote_info}
        host={props.hosts?.find((host) => host.host_id === target.host_id)}
        gateways={props.gateways}
        hosts={props.hosts}
        selected_method_id={retryMethodId}
        method_query={previous?.method_query}
        onConnectionChange={props.onConnectionChange}
        onVerified={props.onVerifyHost}
        onConnected={setConnectedTarget}
        onClose={(outcome) => {
          if (outcome === "connected") return;
          if (previous) chooseHost();
          else props.onClose();
        }}
      />
    );
  }
  if (target) {
    return (
      <SessionChoices
        key={targetKey(target)}
        {...props}
        target={connectedTarget ?? target}
        onBack={chooseHost}
        onReconnect={() => {
          const retryTarget = connectedTarget ?? target;
          setTarget(retryTarget);
          setRetryMethodId(retryTarget.kind === "ssh" ? retryTarget.method_id : undefined);
          setConnectedTarget(null);
        }}
      />
    );
  }
  return (
    <HostPicker
      title={t("session_import.host")}
      description={`${t("session_import.host_hint")}${props.discoveryMessage ? `\n${props.discoveryMessage}` : ""}`}
      targets={props.targets}
      hosts={props.hosts}
      previous={previous ?? initial}
      onSelect={(choice) => {
        setPrevious(choice);
        setTarget(resolveTarget(choice));
      }}
      onCancel={props.onClose}
    />
  );
}

function SessionChoices({
  target,
  known,
  onAdd,
  onRetrySave,
  onClose,
  onBack,
  onReconnect,
}: AddExistingSessionFlowProps & {
  target: ConnectionTarget;
  onBack(): void;
  onReconnect(): void;
}) {
  const { t, locale, formatText } = useLocale();
  const [result, setResult] = useState<SessionListResponse | null>(null);
  const [error, setError] = useState<DisplayText | null>(null);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let cancelled = false;
    // Like SSH probes, wait out StrictMode's effect replay before contacting the host.
    queueMicrotask(() => {
      if (cancelled) return;
      void listSessions(target).then(
        (response) => { if (!cancelled) setResult(response); },
        (failure: unknown) => { if (!cancelled) setError(localizedErrorText(failure)); },
      );
    });
    return () => { cancelled = true; };
  }, [target, attempt]);

  const title = t("session_import.title", { host: targetLabel(target, locale) });
  if (result) return <SessionImportPicker title={title} discovery={result} known={known}
    onAdd={onAdd} onRetrySave={onRetrySave} onClose={onClose} onBack={onBack} />;

  return <QuickInput
    key={error ? "failed" : "loading"}
    title={title}
    description={error ? t("session_import.failed") : undefined}
    error={error ? formatText(error) : null}
    mode={error ? { kind: "pick", choices: [
      { id: "retry", label: t("session_import.retry") },
      { id: "done", label: t("session_import.done") },
    ] } : { kind: "progress", message: t("session_import.discovering") }}
    onSubmit={(id) => {
      if (id === "done") return onClose();
      if (target.kind === "ssh") return onReconnect();
      setError(null);
      setAttempt((current) => current + 1);
    }}
    onBack={onBack}
    onCancel={onClose}
  />;
}
