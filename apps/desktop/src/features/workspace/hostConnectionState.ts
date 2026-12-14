import { message, textSignature, type DisplayText } from "../i18n/messages";
import type {
  HostConnectionObservation,
  HostConnectionOperation,
  HostConnectionStatus,
  SshConnectionStatus,
  SshConnectionTarget,
} from "../../lib/types";

interface HostObservation {
  observation: HostConnectionObservation;
  /** Only configured routes with a usable master qualify for direct attachment. */
  connected_methods: readonly SshConnectionTarget[];
  manually_disconnected: boolean;
  disconnect_incomplete: boolean;
}

export interface HostConnectionModel extends HostObservation {
  operation: HostConnectionOperation;
}

export interface MethodObservation {
  name: DisplayText;
  saved_target?: SshConnectionTarget;
  status: SshConnectionStatus | null;
  error: DisplayText | null;
}

export interface HostObservationResult extends HostObservation {
  usable_connection: boolean;
}

const idleOperation = (): HostConnectionOperation => ({
  kind: null, state: "idle", method_name: null, message: null,
});

export function emptyHostConnection(stale = false): HostConnectionModel {
  return {
    observation: {
      availability: "unknown", completeness: "pending", method_names: [],
      failed_method_names: [], message: null, checked_at_ms: null, stale,
    },
    operation: idleOperation(),
    connected_methods: [],
    manually_disconnected: false,
    disconnect_incomplete: false,
  };
}

/** Failed queries establish no absence; any positive observation establishes availability. */
export function aggregateHostObservations(methods: readonly MethodObservation[], checked_at_ms: number): HostObservationResult {
  const connected = methods.filter((method) => method.status?.connected);
  const failures = methods.filter((method) => !method.status);
  const usable = connected.filter((method) => !method.status?.manually_disconnected);
  const usable_connection = usable.length > 0;
  const complete = methods.length > 0 && failures.length === 0;
  const manually_disconnected = complete && !usable_connection &&
    methods.some((method) => method.status?.manually_disconnected);
  const errors = new Map(failures.map(({ error }) => {
    const diagnostic = error ?? message("host_observation.status_check_failed");
    return [JSON.stringify(textSignature(diagnostic)), diagnostic];
  }));
  const diagnostic = [...errors.values()].reduce<DisplayText | null>((first, next) =>
    first === null ? next : message("host_observation.combine_diagnostics", { first, next }), null);
  return {
    observation: {
      availability: connected.length ? "available" : complete ? "unavailable" : "unknown",
      completeness: complete ? "complete" : failures.length === methods.length ? "failed" : "partial",
      method_names: connected.map((method) => method.name),
      failed_method_names: failures.map((method) => method.name),
      message: methods.length ? diagnostic : message("host_observation.no_ssh_methods"),
      checked_at_ms,
      stale: false,
    },
    connected_methods: usable.flatMap(({ saved_target }) => saved_target ? [saved_target] : []),
    manually_disconnected,
    disconnect_incomplete: manually_disconnected && connected.length > 0,
    usable_connection,
  };
}

export function observeHostConnection(model: HostConnectionModel, result: HostObservationResult): HostConnectionModel {
  return {
    ...model,
    observation: result.observation,
    connected_methods: result.connected_methods,
    manually_disconnected: result.manually_disconnected,
    disconnect_incomplete: result.disconnect_incomplete,
  };
}

export function beginHostOperation(model: HostConnectionModel, kind: "connect" | "disconnect", method_name: string | null): HostConnectionModel {
  return { ...model, operation: { kind, state: "pending", method_name, message: null } };
}

export function failHostOperation(model: HostConnectionModel, kind: "connect" | "disconnect", message: DisplayText): HostConnectionModel {
  return { ...model, operation: { ...model.operation, kind, state: "failed", message } };
}

export function finishHostConnection(model: HostConnectionModel, connected: boolean): HostConnectionModel {
  return {
    ...model,
    operation: idleOperation(),
    // Wait for the post-operation poll before using a previously observed route.
    connected_methods: [],
    ...(connected ? { manually_disconnected: false, disconnect_incomplete: false } : {}),
  };
}

export function finishHostDisconnect(checked_at_ms: number): HostConnectionModel {
  const model = emptyHostConnection();
  return {
    ...model,
    observation: { ...model.observation, availability: "unavailable", completeness: "complete", checked_at_ms },
    manually_disconnected: true,
  };
}

/** Compatibility state summarizes evidence; operation never overwrites available transport. */
export function hostConnectionStatus(model: HostConnectionModel): HostConnectionStatus {
  const { observation, operation } = model;
  const disconnect_failed = operation.kind === "disconnect" && operation.state === "failed";
  const state: HostConnectionStatus["state"] = operation.kind === "disconnect" && operation.state === "pending" ? "disconnecting"
    : disconnect_failed || model.disconnect_incomplete ? "error"
    : observation.availability === "available" ? "connected"
    : operation.kind === "connect" && operation.state === "pending" ? "connecting"
    : operation.state === "failed" || observation.completeness === "failed" || observation.completeness === "partial" ? "error"
    : observation.availability === "unavailable" ? "disconnected" : "checking";
  const diagnostic = operation.message ?? observation.message ?? (
    model.disconnect_incomplete ? message("host_observation.incomplete_disconnect")
      : model.manually_disconnected && operation.state === "idle" ? message("host_observation.manual_resume") : null
  );
  return { state, method_names: observation.method_names, message: diagnostic,
    manually_disconnected: model.manually_disconnected, observation, operation };
}
