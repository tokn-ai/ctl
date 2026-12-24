import { describe, expect, it } from "vitest";
import type { LocalPortForward, TcpListener } from "../../lib/types";
import { indexListeners, matchListener } from "./remoteListeners";

const rule: LocalPortForward = {
  forward_id: "reports", bind_address: "127.0.0.1", local_port: 15432,
  remote_host: "127.0.0.1", remote_port: 5432,
};
const tcp: TcpListener = { bind_address: "0.0.0.0", port: 5432 };
const udp: TcpListener = { ...tcp, protocol: "udp" };

describe("remote listener observations", () => {
  it.each([
    ["localhost", "::1", "listening"],
    ["LOCALHOST.", "0.0.0.0", "listening"],
    ["[::1]", "::", "listening"],
    ["[::1]:8000", "::1", "unknown"],
    ["0:0:0:0:0:0:0:1", "::1", "listening"],
    ["::1", "0.0.0.0", "not_listed"],
    ["127.0.0.1", "::", "unknown"],
    ["127.0.0.1", "::1", "not_listed"],
    ["127.0.0.2", "127.0.0.1", "not_listed"],
    ["127.0.0.2", "0.0.0.0", "listening"],
    ["192.0.2.1", "192.0.2.1", "listening"],
    ["192.0.2.2", "192.0.2.1", "unknown"],
    ["service.example", "0.0.0.0", "unknown"],
    ["2001:db8::1", "::", "unknown"],
  ])("matches %s against %s as %s", (remote_host, bind_address, state) => {
    const index = indexListeners({ listeners: [{ ...tcp, bind_address }], warnings: [] }, 123);
    expect(matchListener(index, { ...rule, remote_host })).toEqual({ state, checked_at_ms: 123 });
  });

  it("matches the remote port and each requested transport independently", () => {
    const observe = (listeners: TcpListener[]) => matchListener(
      indexListeners({ listeners, warnings: [], udp_supported: true }, 42), { ...rule, protocol: "any" });
    expect(observe([{ ...tcp, port: rule.local_port }]).state).toBe("not_listed");
    expect(observe([tcp])).toMatchObject({ state: "partial", protocol: "tcp" });
    expect(observe([udp])).toMatchObject({ state: "partial", protocol: "udp" });
    expect(observe([tcp, udp]).state).toBe("listening");
    const index = indexListeners({ listeners: [udp], warnings: [] }, 42);
    expect(matchListener(index, rule).state).toBe("not_listed");
    expect(matchListener(index, { ...rule, protocol: "udp" }).state).toBe("listening");
  });

  it("accepts listed sockets from incomplete snapshots without inferring missing ones", () => {
    const legacy = indexListeners({ listeners: [tcp], warnings: [] }, 42);
    const incomplete = indexListeners({ listeners: [tcp], udp_supported: true, warnings: ["Unavailable"] }, 42);
    for (const index of [legacy, incomplete]) {
      expect(matchListener(index, rule).state).toBe("listening");
      expect(matchListener(index, { ...rule, protocol: "udp" }).state).toBe("unknown");
      expect(matchListener(index, { ...rule, protocol: "any" }).state).toBe("unknown");
    }
    expect(matchListener(incomplete, { ...rule, remote_port: 8000 }).state).toBe("unknown");
  });
});
