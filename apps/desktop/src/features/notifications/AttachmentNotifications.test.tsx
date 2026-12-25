// @vitest-environment jsdom
import { formatText } from "../i18n/messages";
import { act, cleanup, renderHook } from "@testing-library/react";
import { StrictMode, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AttachmentViewState, SessionSummary } from "../../lib/types";
import { initialAttachmentState, transitionAttachment } from "../attachment/attachmentState";
import { COMMAND_IDS, INTERNAL_COMMAND_IDS } from "../commands/commandIds";
import { sessionKey } from "../targets/targets";
import { AttachmentNotifications } from "./AttachmentNotifications";
import { NotificationProvider, useNotificationEnvironment } from "./NotificationContext";
import { NotificationStore } from "./NotificationStore";
import { useAttachmentNotifications } from "./useAttachmentNotifications";

afterEach(cleanup);

const session: SessionSummary = {
  target: { kind: "local" }, session_id: "shell", terminal_id: "primary", name: "shell", status: "running",
  terminal_size: { columns: 80, rows: 24, pixel_width: null, pixel_height: null }, next_sequence: "0",
};
const connecting = transitionAttachment(initialAttachmentState(), {
  type: "begin", intent: "attach", session, resume_from: null, resize_with_window: false,
});
const failed = transitionAttachment(connecting, {
  type: "failed", code: "transport_error", message: "Connection interrupted.", resume_from: null,
});
const history_ready: AttachmentViewState = {
  ...failed, phase: "attached", message: null, error_code: null, history_loading: false,
};

function setup(windows_client = false) {
  const store = new NotificationStore();
  const registry = new AttachmentNotifications(store, windows_client);
  const owner = registry.createOwner();
  const reconnect = vi.fn(async () => {});
  const report = (state: AttachmentViewState) => registry.report(owner, state, reconnect);
  return { store, registry, owner, reconnect, report };
}

function showPane(owner: string) {
  return { label: { id: "notifications.show_pane" }, command_id: INTERNAL_COMMAND_IDS.showNotificationPane, args: { value: owner } };
}

describe("attachment notification lifecycle", () => {
  const interrupted = transitionAttachment(history_ready, { type: "closed", reason: "connection_closed", next_sequence: "0" });
  const waiting = transitionAttachment(interrupted, { type: "retry_scheduled", retry_at_ms: 1000 });

  it("keeps one quiet, actionable history entry for a previously live pane during automatic retries", () => {
    const { store, owner, report } = setup();
    report(history_ready);
    report(interrupted);
    const { id } = store.snapshot().entries[0];
    report(waiting);
    expect(store.snapshot().entries).toMatchObject([{
      id, severity: "warning", title: { id: "session.disconnected" }, toast_visible: false,
      actions: [{ command_id: COMMAND_IDS.reconnectNotificationAttachment }, showPane(owner)],
    }]);
    report({ ...connecting, phase: "reconnecting" });
    expect(store.snapshot().entries).toMatchObject([{ id, toast_visible: false, actions: [showPane(owner)] }]);
    report(failed);
    expect(store.snapshot().entries).toMatchObject([{ id, severity: "warning", occurrence_count: 1, toast_visible: false }]);
    report(history_ready);
    expect(store.snapshot().entries).toMatchObject([{ id, resolved_at: expect.any(Number), toast_visible: false, actions: [] }]);
  });

  it.each(["timeout", "incompatible", "manual"])("surfaces a failed recovery once (%s)", (outcome) => {
    const { registry, owner, reconnect, report, store } = setup();
    report(history_ready);
    report(waiting);
    const { id } = store.snapshot().entries[0];
    expect(store.snapshot().entries[0].toast_visible).toBe(false);
    const result = outcome === "timeout" ? transitionAttachment(waiting, { type: "retry_exhausted" })
      : outcome === "incompatible" ? { ...failed, error_code: "protocol_version_mismatch" } : failed;
    const attempt = outcome === "manual" ? 1 : 0;
    registry.report(owner, result, reconnect, attempt);
    registry.report(owner, result, reconnect, attempt);
    expect(store.snapshot().entries).toMatchObject([{
      id, severity: "error", title: { id: "attachment.connection_failed" }, occurrence_count: 1, toast_visible: true,
    }]);
  });

  it("respects dismissal during an automatic interruption even if the retries expire", () => {
    const { store, report } = setup();
    report(history_ready);
    report(interrupted);
    store.dismiss(store.snapshot().entries[0].id);
    report(waiting);
    report(transitionAttachment(waiting, { type: "retry_exhausted" }));
    expect(store.snapshot().entries).toEqual([]);
  });

  it.each(["hide", "dismiss"] as const)("preserves %s through real automatic retry transitions", (dismiss) => {
    const { store, report } = setup();
    report(failed);
    store[dismiss](store.snapshot().entries[0].id);
    for (let attempt = 0; attempt < 3; attempt++) {
      report(transitionAttachment(failed, { type: "retry_scheduled", retry_at_ms: 1000 }));
      report({ ...connecting, phase: "reconnecting" });
      report({ ...failed, message: `Retry ${attempt + 1} failed with another diagnostic.` });
    }
    expect(store.snapshot().entries.filter((entry) => entry.toast_visible)).toEqual([]);
    expect(store.snapshot().entries).toHaveLength(dismiss === "hide" ? 1 : 0);
    if (dismiss === "hide") expect(store.snapshot().entries[0].occurrence_count).toBe(1);
    report(transitionAttachment(failed, { type: "retry_exhausted" }));
    if (dismiss === "hide") expect(store.snapshot().entries[0]).toMatchObject({
      title: { id: "attachment.connection_failed" }, toast_visible: false, occurrence_count: 1,
      message: { id: "attachment.retries_exhausted" },
    });
    else expect(store.snapshot().entries).toEqual([]);
  });

  it("offers an explicit reconnect when retry_wait is the first observable state", async () => {
    const { store, report, registry, owner, reconnect } = setup();
    report(transitionAttachment(failed, { type: "retry_scheduled", retry_at_ms: 1000 }));
    expect(store.snapshot().entries).toMatchObject([{ severity: "error", title: { id: "attachment.connection_failed" },
      actions: [{ label: { id: "session.reconnect" }, command_id: COMMAND_IDS.reconnectNotificationAttachment, args: { value: owner } }, showPane(owner)],
    }]);
    expect(registry.canReconnect(owner)).toBe(true);
    await registry.reconnect(owner);
    expect(reconnect).toHaveBeenCalledOnce();
  });

  it("resolves an error only after attachment succeeds, then reports a later recurrence", () => {
    const { store, report, owner } = setup();
    report(failed);
    report(transitionAttachment(failed, { type: "retry_scheduled", retry_at_ms: 1000 }));
    report({ ...connecting, phase: "reconnecting" });
    expect(store.snapshot().entries).toMatchObject([{ resolved_at: null, toast_visible: true, occurrence_count: 1, actions: [showPane(owner)] }]);
    report({ ...failed, phase: "attached", error_code: null, message: null });
    expect(store.snapshot().entries).toMatchObject([{
      resolved_at: expect.any(Number), toast_visible: false, actions: [], occurrence_count: 1,
    }]);
    report({ ...connecting, phase: "reconnecting" });
    expect(store.snapshot().entries[0].actions).toEqual([]);
    report(failed);
    expect(store.snapshot().entries).toMatchObject([{ resolved_at: null, toast_visible: true, occurrence_count: 2 }]);
  });

  it("resolves a root open's earlier failure when the response supplies its pane identity", () => {
    const { store, report } = setup();
    report({ ...failed, session: { ...session, terminal_id: undefined } });
    report({ ...connecting, phase: "reconnecting", session: { ...session, terminal_id: undefined } });
    report({ ...failed, phase: "attached", error_code: null, message: null });
    expect(store.snapshot().entries).toMatchObject([{ resolved_at: expect.any(Number), toast_visible: false }]);
  });

  it.each([
    { name: "session", previous_session: { ...session, terminal_id: undefined }, next_session: { ...session, session_id: "another-session" } },
    { name: "host", previous_session: { ...session, terminal_id: undefined }, next_session: { ...session, target: { kind: "ssh" as const, host_id: "another-host", destination: "workstation" } } },
    { name: "pane", previous_session: session, next_session: { ...session, terminal_id: "secondary" } },
  ])("does not resolve an earlier failure when its owner switches $name", ({ previous_session, next_session }) => {
    const { store, report } = setup();
    report({ ...failed, session: previous_session });
    report({ ...failed, session: next_session, phase: "attached", error_code: null, message: null });
    expect(store.snapshot().entries).toMatchObject([{ resolved_at: null, toast_visible: true, actions: [] }]);
  });

  it("does not resolve errors on explicit retry or source removal", async () => {
    const { store, registry, owner, report, reconnect } = setup();
    report(failed);
    await registry.reconnect(owner);
    registry.report(owner, { ...connecting, phase: "reconnecting" }, reconnect, 1);
    expect(store.snapshot().entries).toMatchObject([{ resolved_at: null, toast_visible: true, actions: [showPane(owner)] }]);
    registry.remove(owner);
    expect(store.snapshot().entries).toMatchObject([{ resolved_at: null, toast_visible: true, actions: [] }]);
  });

  it("keeps attached warnings deduplicated instead of resolving them on every report", () => {
    const { store, report, owner } = setup();
    const warning = { ...failed, phase: "attached" as const, error_code: null, message: "Another client controls this session's terminal size." };
    report(warning);
    report(warning);
    expect(store.snapshot().entries).toMatchObject([{ resolved_at: null, occurrence_count: 1, actions: [showPane(owner)] }]);
  });

  it("resets deduplication when an attachment is closed and reopened", () => {
    const { store, report, registry, owner, reconnect } = setup();
    report(failed);
    store.dismiss(store.snapshot().entries[0].id);
    registry.remove(owner);
    const replacement = registry.createOwner();
    registry.report(replacement, connecting, reconnect);
    registry.report(replacement, failed, reconnect);
    expect(store.snapshot().entries).toMatchObject([{ toast_visible: true, actions: [{ args: { value: replacement } }, showPane(replacement)] }]);
    expect(registry.canReconnect(owner)).toBe(false);
  });

  it("leaves SSH authentication guidance at its host and session controls", () => {
    const { store, report, registry, reconnect } = setup();
    const target = { kind: "ssh" as const, host_id: "build", destination: "build.example" };
    const blocked = {
      ...failed, session: { ...session, target },
      error_code: "ssh_authentication_required", message: "Authentication needed.",
    };
    const second = { ...blocked, session: { ...blocked.session, session_id: "second", terminal_id: undefined } };
    const second_owner = registry.createOwner();
    const other_owner = registry.createOwner();
    report(blocked);
    registry.report(second_owner, second, reconnect);
    registry.report(other_owner, {
      ...blocked, session: { ...blocked.session, target: { ...target, host_id: "test", destination: "test.example" } },
    }, reconnect);
    expect(store.snapshot().entries).toEqual([]);

    report({ ...blocked, phase: "attached", error_code: null, message: null });
    expect(store.snapshot().entries).toEqual([]);

    registry.report(second_owner, { ...second, phase: "reconnecting", error_code: null, message: null }, reconnect);
    expect(store.snapshot().entries).toEqual([]);
    registry.report(second_owner, {
      ...second, session: { ...second.session, terminal_id: "new-pane" },
      phase: "attached", error_code: null, message: null,
    }, reconnect);
    expect(store.snapshot().entries).toEqual([]);
  });

  it.each(["attachment_cancelled", "ssh_host_disconnected", "session_not_found"])("keeps %s as local session state", (error_code) => {
    const { store, report } = setup();
    report({ ...failed, error_code });
    expect(store.snapshot().entries).toEqual([]);
  });

  it("keeps ended sessions, input denials, and layout ownership feedback local", () => {
    const { store, report } = setup();
    report({ ...history_ready, phase: "ended", message: "Session ended with exit code 1." });
    report({ ...history_ready, input_lease_request: { status: "denied" } });
    report({ ...history_ready, message_kind: "layout", message: "Another attachment holds resize control." });
    expect(store.snapshot().entries).toEqual([]);
    report({ ...history_ready, message_kind: null, message: "A separate session warning needs attention." });
    expect(store.snapshot().entries).toMatchObject([{
      title: { id: "attachment.session_update" }, severity: "warning", message: "A separate session warning needs attention.", toast_visible: true,
    }]);
  });

  it("shows a new warning only for a fresh rejected input after dismissal", () => {
    const { store, report } = setup();
    const rejected = { ...history_ready, message_kind: "input_rejected" as const, message: { id: "attachment.input_too_large" } };
    report(rejected);
    const warning = store.snapshot().entries[0];
    expect(warning).toMatchObject({ title: { id: "attachment.input_rejected" }, toast_visible: true });
    store.dismiss(warning.id);
    report({ ...rejected });
    expect(store.snapshot().entries).toEqual([]);
    report({ ...rejected, message: { ...rejected.message } });
    expect(store.snapshot().entries).toMatchObject([{ toast_visible: true, message: rejected.message }]);
  });

  it("preserves read state when automatic retry diagnostics change", () => {
    const { store, report } = setup();
    report(failed);
    store.setCenterOpen(true);
    store.setCenterOpen(false);
    report({ ...connecting, phase: "reconnecting" });
    report({ ...failed, message: "The retry timed out." });
    expect(store.snapshot().entries).toMatchObject([{
      title: { id: "attachment.connection_failed" }, message: "The retry timed out.", read: true, toast_visible: false, occurrence_count: 1,
    }]);
  });

  it("retries the specified pane using its latest callback and rejects stale actions", async () => {
    const { store, registry, owner, report, reconnect } = setup();
    report(failed);
    const pane_owner = registry.createOwner();
    const pane = { ...failed, session: { ...session, terminal_id: "secondary" } };
    const retry_pane = vi.fn(async () => {});
    registry.report(pane_owner, pane, retry_pane);
    expect(store.snapshot().entries).toHaveLength(2);
    const latest = vi.fn(async () => {});
    registry.report(pane_owner, pane, latest);
    const action = store.snapshot().entries[0].actions![0];
    expect(action.command_id).toBe(COMMAND_IDS.reconnectNotificationAttachment);
    await registry.reconnect(action.args?.value);
    expect(latest).toHaveBeenCalledOnce();
    expect(retry_pane).not.toHaveBeenCalled();
    expect(reconnect).not.toHaveBeenCalled();
    registry.remove(pane_owner);
    await registry.reconnect(action.args?.value);
    expect(latest).toHaveBeenCalledOnce();
    expect(registry.canReconnect(owner)).toBe(true);
    expect(store.snapshot().entries[0].actions).toEqual([]);
  });

  it("looks up the live pane without reconnecting it", () => {
    const { store, registry, owner, reconnect, report } = setup();
    report(failed);
    const pane_owner = registry.createOwner();
    const pane = { ...failed, session: { ...session, terminal_id: "secondary" } };
    registry.report(pane_owner, pane, reconnect);
    const jump = store.snapshot().entries[0].actions?.[1];
    expect(jump).toEqual(showPane(pane_owner));
    expect(registry.location(jump?.args?.value)).toEqual({ session_key: sessionKey(session), terminal_id: "secondary" });
    expect(registry.location(owner)?.terminal_id).toBe("primary");
    expect(reconnect).not.toHaveBeenCalled();
    registry.remove(pane_owner);
    expect(registry.location(jump?.args?.value)).toBeNull();
    expect(store.snapshot().entries[0].actions).toEqual([]);
  });

  it("uses the controller scope when a pane resolution belongs to the primary attachment", () => {
    const { store, registry, owner, reconnect } = setup();
    const primary = { session_key: sessionKey(session), terminal_id: null };
    registry.report(owner, failed, reconnect, 0, primary);
    expect(registry.location(owner)).toEqual(primary);
    expect(formatText("en", store.snapshot().entries[0].source)).toBe("local · shell");
  });

  it("reports identical failures from an explicit retry or after recovery", async () => {
    const { store, report, registry, owner } = setup();
    report(failed);
    store.dismiss(store.snapshot().entries[0].id);
    await registry.reconnect(owner);
    report({ ...connecting, phase: "reconnecting" });
    report(failed);
    expect(store.snapshot().entries).toHaveLength(1);
    store.dismiss(store.snapshot().entries[0].id);
    report({ ...failed, phase: "attached", error_code: null, message: null });
    report(failed);
    expect(store.snapshot().entries).toHaveLength(1);
  });

  it("counts an explicit retry as another occurrence of a retained incident", async () => {
    const { store, report, registry, owner } = setup();
    report(failed);
    const id = store.snapshot().entries[0].id;
    store.hide(id);
    await registry.reconnect(owner);
    report({ ...connecting, phase: "reconnecting" });
    report(failed);
    expect(store.snapshot().entries).toMatchObject([{ id, occurrence_count: 2, toast_visible: true }]);
  });

  it("retains pane history warnings across retry snapshots and clears obsolete recovery actions", () => {
    const { store, report } = setup();
    report({ ...history_ready, history_gap: true });
    store.dismiss(store.snapshot().entries[0].id);
    report(failed);
    report({ ...connecting, phase: "reconnecting" });
    report({ ...history_ready, history_gap: true });
    expect(store.snapshot().entries).toHaveLength(1);
    expect(store.snapshot().entries[0].actions).toEqual([]);
  });

  it.each([false, true])("does not warn while retained history is loading (gap=%s)", (history_gap) => {
    const { store, report } = setup();
    report({ ...history_ready, history_gap, history_loading: true });
    expect(store.snapshot().entries).toEqual([]);
  });

  it.each(["attached", "ended"] as const)("hides a warning during loading and resolves only confirmed %s recovery", (phase) => {
    const { store, report, owner } = setup();
    report({ ...history_ready, history_gap: true });
    const id = store.snapshot().entries[0].id;
    expect(store.snapshot().entries).toMatchObject([{
      id, title: { id: "attachment.earlier_output" }, toast_visible: false, resolved_at: null,
      message: { id: "attachment.earlier_output_detail" }, actions: [showPane(owner)],
    }]);

    report({ ...history_ready, history_gap: true, history_loading: true });
    expect(store.snapshot().entries).toMatchObject([{ id, toast_visible: false, resolved_at: null, occurrence_count: 1 }]);
    report({ ...history_ready, phase, history_gap: false, history_loading: true });
    expect(store.snapshot().entries[0].resolved_at).toBeNull();

    report({ ...history_ready, phase, history_gap: false, history_limited: true });
    expect(store.snapshot().entries).toMatchObject([{ id, toast_visible: false, resolved_at: expect.any(Number), occurrence_count: 1, actions: [] }]);

    report({ ...history_ready, phase, history_gap: true });
    expect(store.snapshot().entries).toMatchObject([{ id, toast_visible: false, resolved_at: null, occurrence_count: 2 }]);
  });

  it.each(["disconnected", "retry_wait", "reconnecting", "error"] as const)("does not treat a %s snapshot with no gap as confirmed recovery", (phase) => {
    const { store, report } = setup();
    report({ ...history_ready, history_gap: true });
    report({ ...history_ready, phase, history_gap: false });
    expect(store.snapshot().entries[0].resolved_at).toBeNull();
    report({ ...history_ready, phase, history_gap: false, history_loading: true });
    expect(store.snapshot().entries).toMatchObject([{ toast_visible: false, resolved_at: null }]);
  });

  it.each(["hide", "dismiss"] as const)("preserves history-warning %s and deduplication when loading finishes with the same gap", (action) => {
    const { store, report } = setup();
    report({ ...history_ready, history_gap: true });
    store[action](store.snapshot().entries[0].id);
    report({ ...connecting, phase: "reconnecting", history_gap: false, history_loading: true });
    report({ ...history_ready, history_gap: true });
    expect(store.snapshot().entries.filter((entry) => entry.toast_visible)).toEqual([]);
    if (action === "hide") expect(store.snapshot().entries).toMatchObject([{ occurrence_count: 1, resolved_at: null }]);
    else expect(store.snapshot().entries).toEqual([]);
  });

  it.each([session, { ...session, target: { kind: "ssh" as const, host_id: "remote", destination: "workstation" } }])(
    "retains confirmed component recovery for $target.kind panes", (session) => {
      const { store, registry, owner, report } = setup();
      report({ ...failed, session, error_code: "protocol_version_mismatch" });
      expect(store.snapshot().entries[0].actions).toMatchObject([{ command_id: COMMAND_IDS.recoverSessionComponents }, showPane(owner)]);
      expect(registry.recoverySession(owner)).toBe(session);
      expect(registry.canReconnect(owner)).toBe(false);
      report({ ...failed, session, phase: "attached", error_code: null, message: null });
      expect(registry.recoverySession(owner)).toBeNull();
      expect(store.snapshot().entries[0].actions).toEqual([]);
    },
  );

  it.each([
    { name: "Windows host", windows_client: false, remote_platform: "windows" as const, guidance: "Update the components on the Windows host, then reconnect." },
    { name: "Windows client", windows_client: true, remote_platform: "unix" as const, guidance: "Update the remote components on the host, then reconnect." },
  ])("offers manual component recovery for a $name", ({ windows_client, remote_platform, guidance }) => {
    const { store, registry, owner, report } = setup(windows_client);
    const remote_session = { ...session, target: { kind: "ssh" as const, host_id: "remote", destination: "workstation", remote_platform } };
    report({ ...failed, session: remote_session, error_code: "protocol_version_mismatch", message: "The daemon protocol does not match this app." });
    expect(store.snapshot().entries).toMatchObject([{
      title: { id: "attachment.connection_failed" }, toast_visible: true,
      message: { id: remote_platform === "windows" ? "attachment.windows_guidance" : "attachment.remote_guidance",
        values: { detail: "The daemon protocol does not match this app." } },
      actions: [{ label: { id: "attachment.connect_host" }, command_id: COMMAND_IDS.connectHost, args: { target_key: "host:remote" } }, showPane(owner)],
    }]);
    const original = store.snapshot().entries[0];
    expect(formatText("en", original.message)).toBe(`The daemon protocol does not match this app. ${guidance}`);
    expect(formatText("zh-Hans", original.title)).toBe("会话连接失败");
    store.hide(original.id);
    report({ ...failed, session: remote_session, error_code: "protocol_version_mismatch", message: "The daemon protocol does not match this app." });
    expect(store.snapshot().entries[0]).toMatchObject({ id: original.id, toast_visible: false, occurrence_count: 1 });
    expect(registry.recoverySession(owner)).toBeNull();
    expect(registry.canReconnect(owner)).toBe(false);
    report({ ...history_ready, session: remote_session });
    expect(store.snapshot().entries[0]).toMatchObject({ resolved_at: expect.any(Number), actions: [] });
  });

  it("offers the host connection flow to set up Windows components", () => {
    const { store, registry, owner, report } = setup();
    const message = "Install Windows components with ctlup, then reconnect.";
    report({
      ...failed, error_code: "windows_remote_agent_setup_required", message,
      session: { ...session, target: { kind: "ssh", host_id: "remote", destination: "workstation", remote_platform: "windows" } },
    });
    expect(store.snapshot().entries).toMatchObject([{
      message: { id: "attachment.windows_setup_required" },
      actions: [{ label: { id: "attachment.connect_host" }, command_id: COMMAND_IDS.connectHost, args: { target_key: "host:remote" } }, showPane(owner)],
    }]);
    expect(registry.recoverySession(owner)).toBeNull();
    expect(registry.canReconnect(owner)).toBe(false);
  });

  it("detects Windows clients while preserving local daemon recovery", () => {
    const platform = vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32");
    const store = new NotificationStore();
    const registry = new AttachmentNotifications(store);
    platform.mockRestore();
    const owner = registry.createOwner();
    const reconnect = vi.fn(async () => {});
    registry.report(owner, { ...failed, error_code: "protocol_version_mismatch" }, reconnect);
    expect(registry.recoverySession(owner)).toBe(session);
    expect(store.snapshot().entries[0].actions).toMatchObject([{ label: { id: "attachment.restart_local" }, command_id: COMMAND_IDS.recoverSessionComponents }, showPane(owner)]);
    registry.report(owner, {
      ...failed, error_code: "protocol_version_mismatch",
      session: { ...session, target: { kind: "ssh", host_id: "remote", destination: "workstation" } },
    }, reconnect);
    expect(registry.recoverySession(owner)).toBeNull();
    expect(store.snapshot().entries[0].actions).toMatchObject([{ label: { id: "attachment.connect_host" }, command_id: COMMAND_IDS.connectHost }, showPane(owner)]);
  });

  it("does not let a retiring owner clear a replacement pane's failure", () => {
    const { store, report, registry, owner, reconnect } = setup();
    report(failed);
    const replacement = registry.createOwner();
    registry.report(replacement, failed, reconnect);
    expect(registry.location(owner)).toBeNull();
    registry.remove(owner);
    expect(registry.canReconnect(replacement)).toBe(true);
    expect(registry.location(replacement)?.terminal_id).toBe("primary");
    expect(store.snapshot().entries[0].actions).toMatchObject([{ args: { value: replacement } }, showPane(replacement)]);
    expect(store.snapshot().entries[0].resolved_at).toBeNull();
  });

  it("does not let a stale attached owner resolve a replacement pane's failure", () => {
    const { store, report, registry, reconnect } = setup();
    report(failed);
    const replacement = registry.createOwner();
    registry.report(replacement, failed, reconnect);
    report({ ...failed, phase: "attached", error_code: null, message: null });
    expect(registry.canReconnect(replacement)).toBe(true);
    expect(store.snapshot().entries).toMatchObject([{
      resolved_at: null, toast_visible: true, actions: [{ args: { value: replacement } }, showPane(replacement)],
    }]);
  });

  it("retires the prior source when an older owner moves to a pane with a newer owner", () => {
    const { store, registry, owner, report, reconnect } = setup();
    const secondary = { ...failed, session: { ...session, terminal_id: "secondary" } };
    report(failed);
    const newer_owner = registry.createOwner();
    registry.report(newer_owner, secondary, reconnect);
    report({ ...secondary, phase: "attached" });
    expect(registry.location(owner)).toBeNull();
    expect(registry.location(newer_owner)?.terminal_id).toBe("secondary");
    expect(store.snapshot().entries[1].actions).toEqual([]);
  });

  it("survives StrictMode effect replay and releases actions on real unmount", async () => {
    const register = vi.spyOn(AttachmentNotifications.prototype, "createOwner");
    const store = new NotificationStore();
    const wrapper = ({ children }: { children: ReactNode }) => <StrictMode><NotificationProvider store={store}>{children}</NotificationProvider></StrictMode>;
    const hook = renderHook(() => {
      useAttachmentNotifications({ state: failed, reconnect: vi.fn(async () => {}), connection_attempt: 0 });
      return useNotificationEnvironment()!;
    }, { wrapper });
    await act(async () => {});
    expect(register).toHaveBeenCalledOnce();
    register.mockRestore();
    expect(store.snapshot().entries).toMatchObject([{ occurrence_count: 1 }]);
    const registry = hook.result.current.attachments;
    const owner = store.snapshot().entries[0].actions![0].args!.value;
    await act(async () => hook.unmount());
    expect(registry.canReconnect(owner)).toBe(false);
    expect(store.snapshot().entries[0].actions).toEqual([]);
  });
});
