import { useRef, useState } from "react";
import { localizedErrorText } from "../../lib/errors";
import type { ConnectionTarget, PortForwardTarget, WorkspacePortForward } from "../../lib/types";
import { LocalizedError, type DisplayText } from "../i18n/messages";
import type { useWorkspace } from "../workspace/useWorkspace";
import type { PortForwardingController } from "./usePortForwarding";
import { usePortInspection } from "./usePortInspection";

type Workspace = Pick<ReturnType<typeof useWorkspace>, "viewRef" | "replaceView" | "isClosing" | "port_forwards" |
  "targets" | "refreshHostDiscovery" | "ready" | "closing">;
type Change = "start" | "stop" | "save" | "delete";

export function usePortControls(
  workspace: Workspace,
  controller: PortForwardingController,
  prepare: (target: ConnectionTarget) => Promise<ConnectionTarget>,
  isConnected: (target: ConnectionTarget) => boolean,
  visible: boolean,
) {
  // Include verification and durable writes in the same lock as the daemon action.
  const locks = useRef(new Map<string, Change>());
  const [pending, setPending] = useState<ReadonlyMap<string, Change>>(new Map());
  const [errors, setErrors] = useState<ReadonlyMap<string, DisplayText>>(new Map());

  async function run(id: string, action: Change, operation: () => Promise<void>) {
    if (workspace.isClosing() || locks.current.has(id) || controller.busy.has(id)) {
      throw new LocalizedError("ports.forward_changed");
    }
    locks.current.set(id, action);
    setPending(new Map(locks.current));
    setErrors((previous) => {
      if (!previous.has(id)) return previous;
      const next = new Map(previous);
      next.delete(id);
      return next;
    });
    try {
      await operation();
    } finally {
      locks.current.delete(id);
      setPending(new Map(locks.current));
    }
  }

  async function verify(target: PortForwardTarget) {
    const current = workspace.viewRef.current.targets.find((item) => item.kind === target.kind && item.host_id === target.host_id);
    if (current?.kind === "local_wsl") return current;
    if (current?.kind !== "ssh") throw new LocalizedError("ports.host_missing");
    const verified = await prepare(current);
    if (verified.kind !== "ssh" || verified.host_id !== target.host_id || workspace.isClosing()) {
      throw new LocalizedError("ports.forward_changed");
    }
    if (!current.remote_info && verified.remote_info) await controller.selectTarget(verified);
    return verified;
  }

  function report(id: string, failure: unknown) {
    setErrors((previous) => new Map(previous).set(id, localizedErrorText(failure)));
  }

  async function change(target: PortForwardTarget, forward: WorkspacePortForward, enabled: boolean) {
    const id = forward.forward_id;
    try {
      await run(id, enabled ? "start" : "stop", async () => {
        const route = enabled ? await verify(target) : target;
        await controller.setEnabled(route, forward, enabled, { feedback: "inline" });
      });
      return true;
    } catch (failure) {
      report(id, failure);
      return false;
    }
  }

  async function save(target: PortForwardTarget, previous: WorkspacePortForward | undefined,
    forward: WorkspacePortForward, start: boolean) {
    const id = forward.forward_id;
    await run(id, "save", async () => {
      const route = !start && previous ? target : await verify(target);
      // Commit the definition before requesting a listener. A rejected start
      // still leaves exactly one editable rule with its original ID.
      await workspace.replaceView((view) => {
        const existing = view.port_forwards.find((item) => item.forward_id === id);
        if (forward.host_id !== route.host_id || existing !== previous || existing?.enabled || forward.enabled ||
          !view.hosts.some((host) => host.host_id === route.host_id)) throw new LocalizedError("ports.forward_changed");
        return { ...view, port_forwards: existing
          ? view.port_forwards.map((item) => item === existing ? forward : item)
          : [...view.port_forwards, forward] };
      });
      if (!start) return;
      try {
        await controller.setEnabled(route, forward, true, { feedback: "inline" });
      } catch (failure) {
        report(id, failure);
      }
    });
  }

  async function remove(target: PortForwardTarget, forward: WorkspacePortForward) {
    const id = forward.forward_id;
    await run(id, "delete", async () => {
      if (!workspace.viewRef.current.port_forwards.includes(forward)) throw new LocalizedError("ports.forward_changed");
      if (forward.enabled || controller.statuses.has(id)) {
        await controller.setEnabled(target, forward, false, { feedback: "inline" });
      }
      await workspace.replaceView((view) => {
        const current = view.port_forwards.find((item) => item.forward_id === id);
        if (!current || current.enabled || current.host_id !== target.host_id) throw new LocalizedError("ports.forward_changed");
        return { ...view, port_forwards: view.port_forwards.filter((item) => item !== current) };
      });
    });
  }

  const targets = workspace.targets.filter((target): target is PortForwardTarget => target.kind !== "local");
  const inspection = usePortInspection(workspace, controller, targets, isConnected, visible);
  return {
    ...inspection,
    targets, controller, pending, errors, verify, change, save, remove,
    isBusy: () => locks.current.size > 0 || controller.busy.size > 0,
    saved: workspace.port_forwards,
  };
}

export type PortControls = ReturnType<typeof usePortControls>;
