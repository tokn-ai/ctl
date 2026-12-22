import { readPreference, savePreference } from "../../lib/displayPreferences";
import type { LocalPortForward, PortForwardStatus, WorkspacePortForward } from "../../lib/types";
import { isObservationTime } from "../sessions/sessionObservation";

export function sameForward(left: LocalPortForward, right: LocalPortForward) {
  return left.forward_id === right.forward_id && left.bind_address === right.bind_address &&
    left.local_port === right.local_port && left.remote_host === right.remote_host &&
    left.remote_port === right.remote_port && (left.protocol ?? "tcp") === (right.protocol ?? "tcp");
}

function readUsage(preference: string): Map<string, number> {
  try {
    const stored: unknown = JSON.parse(readPreference(preference) ?? "{}");
    if (stored && typeof stored === "object" && !Array.isArray(stored)) {
      return new Map(Object.entries(stored).filter((item): item is [string, number] => isObservationTime(item[1])));
    }
  } catch { /* A damaged preference does not affect the saved rules. */ }
  return new Map();
}

// Only stable saved rule IDs and timestamps go to disk. Never save the remote
// socket list or a CLI rule. Disabling and renaming keep the observation.
export class PortUsage {
  private readonly preference: string | null;
  private readonly times: Map<string, number>;
  private definitions = new Map<string, WorkspacePortForward>();

  constructor(scope: string | null) {
    this.preference = scope === null ? null : "ctmux.desktop.port_last_use." + scope;
    this.times = this.preference ? readUsage(this.preference) : new Map();
  }

  private save() {
    if (this.preference) savePreference(this.preference, this.times.size ? JSON.stringify(Object.fromEntries(this.times)) : null);
  }

  sync(saved: readonly WorkspacePortForward[]) {
    const current = new Map(saved.map((forward) => [forward.forward_id, forward]));
    let changed = false;
    for (const id of this.times.keys()) {
      const previous = this.definitions.get(id);
      const next = current.get(id);
      if (!next || (previous && (previous.host_id !== next.host_id || !sameForward(previous, next)))) {
        this.times.delete(id);
        changed = true;
      }
    }
    this.definitions = current;
    if (changed) this.save();
  }

  observe(host_id: string, statuses: Iterable<Pick<PortForwardStatus, "forward" | "last_used_at_ms">>) {
    let changed = false;
    for (const { forward, last_used_at_ms } of statuses) {
      if (!isObservationTime(last_used_at_ms)) continue;
      const id = forward.forward_id;
      const saved = this.definitions.get(id);
      if (saved?.host_id !== host_id || !sameForward(saved, forward) || last_used_at_ms <= (this.times.get(id) ?? 0)) continue;
      this.times.set(id, last_used_at_ms);
      changed = true;
    }
    if (changed) this.save();
  }

  lastUsedAt(forward: WorkspacePortForward) {
    const saved = this.definitions.get(forward.forward_id);
    if (!saved || (saved.host_id === forward.host_id && sameForward(saved, forward))) return this.times.get(forward.forward_id);
  }
}
