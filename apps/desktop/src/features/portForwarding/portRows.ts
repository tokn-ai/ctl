import type { PortForwardTarget, WorkspacePortForward } from "../../lib/types";
import type { DisplayText } from "../i18n/messages";
import type { PortControls } from "./usePortControls";
import type { RemoteListenerObservation } from "./useRemoteListeners";

export function endpoint(host: string, port: number) {
  return (host.includes(":") && !host.startsWith("[") ? "[" + host + "]" : host) + ":" + port;
}

export type PortState = "starting" | "stopping" | "saving" | "deleting" | "active" | "stopped" |
  "retry_needed" | "waiting_ssh" | "checking" | "unavailable" | "error";

export interface PortRow {
  forward: WorkspacePortForward;
  external: boolean;
  state: PortState;
  detail?: DisplayText | null;
  failure?: DisplayText;
  busy: boolean;
  canStop: boolean;
  paused: boolean;
  unavailable: boolean;
  last_used_at_ms?: number;
  remote: RemoteListenerObservation | null;
}

const changing = { start: "starting", stop: "stopping", save: "saving", delete: "deleting" } as const;

export function portRows(model: PortControls, target: PortForwardTarget): PortRow[] {
  const { saved, controller } = model;
  const host = target.host_id!;
  const unavailable = target.kind === "ssh" && !!target.unavailable;
  function row(forward: WorkspacePortForward, external: boolean): PortRow {
    const id = forward.forward_id;
    const operation = controller.pending.get(id) ?? model.pending.get(id);
    const observed = controller.statuses.get(id);
    const failure = model.errors.get(id);
    // Requested intent survives a disconnect. Only a live observation can
    // establish that an address is currently listening.
    const canStop = forward.enabled || !!observed;
    let state: PortState;
    if (operation) state = changing[operation];
    else if (observed?.state === "active") state = "active";
    else if (observed?.state === "waiting_for_authentication") state = "waiting_ssh";
    else if (observed?.state === "error") state = "error";
    else if (!forward.enabled) state = "stopped";
    else if (controller.hostErrors.has(host) || unavailable) state = "unavailable";
    else state = controller.checkedHosts.has(host) ? "retry_needed" : "checking";
    return {
      forward, external, state, failure, canStop, detail: observed?.message,
      last_used_at_ms: model.lastUsedAt(forward),
      remote: target.kind === "ssh" ? model.listenerFor(forward) : null,
      paused: controller.pausedHosts.has(host), unavailable, busy: !!operation,
    };
  }
  return [
    ...saved.filter((item) => item.host_id === host).map((item) => row(item, false)),
    ...controller.runtime_forwards.filter((item) => item.host_id === host).map((item) => row(item, true)),
  ].sort((a, b) => a.forward.local_port - b.forward.local_port || a.forward.name.localeCompare(b.forward.name));
}
