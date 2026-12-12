import type { DisplayText } from "../../features/i18n/messages";
import { useLocale } from "../../features/i18n/LocaleContext";
import { useEffect, useRef, useState } from "react";
import { QuickInput } from "../commands/QuickInput";
import { ConnectHostFlow } from "./ConnectHostFlow";
import { hostSelectorChoices } from "./hostChoices";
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
  const { t, locale } = useLocale();
  const [target, setTarget] = useState<ConnectionTarget | null>(null);
  const [connectedTarget, setConnectedTarget] = useState<ConnectionTarget | null>(null);
  const [retryMethodId, setRetryMethodId] = useState<string | undefined>();
  const connectedRef = useRef(false);
  function chooseHost() {
    connectedRef.current = false;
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
        host={props.hosts?.find((host) => host.host_id === target.host_id)}
        gateways={props.gateways}
        hosts={props.hosts}
        selected_method_id={retryMethodId}
        onConnectionChange={props.onConnectionChange}
        onVerified={props.onVerifyHost}
        onConnected={(verified) => {
          connectedRef.current = true;
          setConnectedTarget(verified);
        }}
        onClose={() => {
          // Successful connections close the SSH flow before discovery starts.
          if (!connectedRef.current) chooseHost();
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
          connectedRef.current = false;
          const retryTarget = connectedTarget ?? target;
          setTarget(retryTarget);
          setRetryMethodId(retryTarget.kind === "ssh" ? retryTarget.method_id : undefined);
          setConnectedTarget(null);
        }}
      />
    );
  }
  return (
    <QuickInput
      title={t("session_import.host")}
      description={`${t("session_import.host_hint")}${props.discoveryMessage ? `\n${props.discoveryMessage}` : ""}`}
      mode={{
        kind: "pick",
        choices: hostSelectorChoices(props.targets, props.hosts, undefined, locale),
      }}
      onSubmit={(key) =>
        setTarget(
          props.targets.find((candidate) => targetKey(candidate) === key) ??
            null,
        )
      }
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
    void listSessions(target).then(
      (response) => { if (!cancelled) setResult(response); },
      (failure: unknown) => { if (!cancelled) setError(localizedErrorText(failure)); },
    );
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
