import { useLocale } from "../../features/i18n/LocaleContext";
import { useState } from "react";
import { QuickInput } from "../commands/QuickInput";
import { SshHostFlow, type SshHostFlowProps } from "./SshHostFlow";
import { hostTarget } from "../../features/workspace/workspaceModel";
import { ConnectionMethodPicker, type MethodSelection } from "./ConnectionMethodPicker";
import { errorMessage } from "../../lib/errors";
import type { ConnectionTarget, WorkspaceHost } from "../../lib/types";

interface ConnectHostFlowProps extends Omit<SshHostFlowProps, "target" | "autoConnect" | "retry_method"> {
  target: ConnectionTarget;
  host?: WorkspaceHost;
  /** Present when the user chose a host with multiple methods, even for an empty search. */
  method_query?: string;
  /** A method already chosen explicitly, such as Connect in host settings. */
  selected_method_id?: string;
}

type MethodStep =
  | { kind: "choose"; previous?: MethodSelection }
  | { kind: "verify"; choice: MethodSelection };

/** Choose a route only when there is a choice, then enter SSH verification. */
export function ConnectHostFlow({
  target,
  host,
  method_query,
  selected_method_id,
  gateways = [],
  ...props
}: ConnectHostFlowProps) {
  const { t, locale } = useLocale();
  // A live refresh must never choose the last remaining route for the user.
  const [initial_host_id] = useState(host?.host_id);
  const [only_method_id] = useState(() =>
    method_query === undefined && host?.connection_methods.length === 1 ? host.connection_methods[0].method_id : undefined);
  const [step, setStep] = useState<MethodStep>({ kind: "choose" });
  const [interruption, setInterruption] = useState<string>();
  const choice = step.kind === "verify" ? step.choice : undefined;
  const method_id = selected_method_id ?? only_method_id ?? choice?.method_id;
  function chooseAgain(previous: MethodSelection) {
    setInterruption(undefined);
    setStep({ kind: "choose", previous });
  }
  const retry_method = choice && !selected_method_id && !props.updateRequired &&
    host && host.host_id === initial_host_id && host.source !== "unavailable" &&
    host.connection_methods.some((method) => method.method_id !== choice.method_id)
    ? { label: choice.label, onChange: () => chooseAgain(choice) }
    : undefined;
  let candidate = target;
  let unavailable = target.kind === "ssh" && (!host || props.updateRequired) ? target.unavailable : undefined;
  const missing_host = initial_host_id ? host?.host_id !== initial_host_id : method_query !== undefined && !host;
  if (!props.updateRequired && missing_host) {
    unavailable = t("host_connect.missing");
  } else if (host && !props.updateRequired) {
    if (host.source === "unavailable") {
      unavailable = t("host_connect.missing");
    } else if (!host.connection_methods.length) {
      unavailable = t("host_connect.no_methods");
    } else if (method_id) {
      if (!host.connection_methods.some((method) => method.method_id === method_id)) {
        unavailable = t("host_connect.missing_method");
      } else {
        try {
          candidate = hostTarget(host, gateways, method_id, props.hosts);
          if (candidate.kind === "ssh") unavailable = candidate.unavailable;
        } catch (failure) {
          unavailable = errorMessage(failure, locale);
        }
      }
    }
  }

  // If the route returns during another refresh, remounting SshHostFlow here
  // would start a second probe without a new user action.
  if (unavailable && !interruption) setInterruption(unavailable);
  if (unavailable || interruption) {
    return (
      <QuickInput
        key="unavailable"
        title={t("host_connect.unavailable")}
        error={unavailable || interruption}
        mode={{ kind: "pick", choices: [
          ...(retry_method ? [{ id: "change_method", label: t("host_connect.change_method") }] : []),
          { id: "close", label: t("host_connect.close") },
        ] }}
        onSubmit={(id) => id === "change_method" ? retry_method?.onChange() : props.onClose()}
        onCancel={props.onClose}
      />
    );
  }

  if (host && !method_id && !props.updateRequired) {
    return <ConnectionMethodPicker
      key={host.host_id} host={host} gateways={gateways} hosts={props.hosts}
      initial_query={method_query}
      previous={step.kind === "choose" ? step.previous : undefined}
      onSelect={(choice) => setStep({ kind: "verify", choice })} onCancel={props.onClose}
    />;
  }

  return <SshHostFlow key={method_id ?? "target"} {...props} target={candidate} gateways={gateways}
    retry_method={retry_method} autoConnect />;
}
