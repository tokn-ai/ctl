import { describe, expect, it, vi } from "vitest";
import type { ConnectionPhase, ConnectionTarget, SessionSummary } from "../../lib/types";
import {
  buildTerminalCommands,
  COMMAND_IDS,
  sessionSwitchCommandId,
} from "./terminalCommands";
import { sessionKey } from "../targets/targets";
import { NUMBERED_TAB_COMMAND_IDS } from "./commandIds";
import { CommandDispatcher } from "./CommandDispatcher";

function session(id: string): SessionSummary {
  return {
    target: { kind: "local" },
    session_id: id,
    name: id,
    status: "running",
    terminal_size: {
      columns: 80,
      rows: 24,
      pixel_width: null,
      pixel_height: null,
    },
    next_sequence: "0",
  };
}

function setup(
  activeSessionId: string | null = "first",
  shortcutPlatform: "macos" | "other" = "macos",
  currentWorkingDirectory: string | null = "/work/ctmux",
  tabIds: readonly string[] = ["first", "second", "third"],
  phase: ConnectionPhase = "attached",
  attachmentSessionId: string | null = activeSessionId,
  pendingCloseSessionId: string | null = null,
  daemonRestartConfirmationPending = false,
  restartingDaemon = false,
  currentWorkingDirectoryDisplay = currentWorkingDirectory,
  closingSessionIds: readonly string[] = [],
  closingTabIds: readonly string[] = [],
) {
  const sessions = [session("first"), session("second"), session("third")];
  const tabs = sessions.filter((candidate) =>
    tabIds.includes(candidate.session_id),
  );
  const identityFor = (sessionId: string | null) =>
    sessionId === null ? null : sessionKey(session(sessionId));
  const actions = {
    showPalette: vi.fn(),
    showAddHost: vi.fn(),
    showConnectHost: vi.fn(),
    showAddRoutedHost: vi.fn(),
    showAddExistingSession: vi.fn(),
    forgetSession: vi.fn(),
    showNewShell: vi.fn(),
    openShellTab: vi.fn(),
    refreshSessions: vi.fn(),
    selectSession: vi.fn(),
    browseAdjacentTab: vi.fn(),
    browseTabAt: vi.fn(),
    closeTab: vi.fn(),
    requestCloseSession: vi.fn(),
    confirmCloseSession: vi.fn(),
    toggleInput: vi.fn(),
    toggleResizeWithWindow: vi.fn(),
    requestResizeControl: vi.fn(),
    reconnect: vi.fn(),
    focusTerminal: vi.fn(),
    requestDaemonRestart: vi.fn(),
    connectHost: vi.fn(),
    configureHost: vi.fn(),
    removeHost: vi.fn(),
    managePortForwards: vi.fn(),
    saveWorkspace: vi.fn(),
    configureKeybindings: vi.fn(),
    reloadKeybindings: vi.fn(),
  };
  const context: Parameters<typeof buildTerminalCommands>[0] = {
    targets: [{ kind: "local" }],
    sessions,
    tab_order: tabs.map(sessionKey),
    unseen_output_keys: new Set<string>(),
    activeSessionKey: identityFor(activeSessionId),
    attachmentSessionKey: identityFor(attachmentSessionId),
    phase,
    inputOwned: true,
    resizeWithWindow: false,
    resizeControlStatus: "available",
    listLoading: false,
    creating: false,
    newShellOpen: false,
    pendingCloseSessionKey: identityFor(pendingCloseSessionId),
    closingSessionKeys: new Set(
      closingSessionIds.map((id) => sessionKey(session(id))),
    ),
    closingTabKeys: new Set(closingTabIds.map((id) => sessionKey(session(id)))),
    terminalReady: true,
    tabLaunchSource: currentWorkingDirectory
      ? { kind: "current", display: currentWorkingDirectoryDisplay ?? currentWorkingDirectory } : null,
    daemonRestartConfirmationPending,
    restartingDaemon,
    shortcutPlatform,
  };
  const commands = buildTerminalCommands(context, actions);
  return { sessions, tabs, actions, commands, context };
}

function findCommand(
  commands: ReturnType<typeof buildTerminalCommands>,
  id: string,
) {
  const command = commands.find((candidate) => candidate.id === id);
  expect(command).toBeDefined();
  return command!;
}

describe("terminal commands", () => {
  it("opens the global import picker unless the user chose a specific host", () => {
    const { context, actions } = setup();
    const remote: ConnectionTarget = { kind: "ssh", host_id: "build", destination: "builder", unavailable: "Preferred method missing" };
    const command = findCommand(buildTerminalCommands({
      ...context, targets: [...context.targets, remote], connectableHostKeys: new Set(["host:build"]),
    }, actions), COMMAND_IDS.addExistingSession);
    expect(command.focusTerminalAfterRun).toBe(false);
    for (const args of [{}, { target_key: "local" }, { target_key: "host:build" }]) {
      expect(command.isEnabled?.(args)).toBe(true);
      command.run(args);
    }
    expect(actions.showAddExistingSession.mock.calls).toEqual([[undefined], [{ kind: "local" }], [remote]]);
  });

  it.each(["missing", "unavailable", "restarting"] as const)("does not open another host for a %s import target", (reason) => {
    const { context, actions } = setup();
    const command = findCommand(buildTerminalCommands({
      ...context, targets: [...context.targets, { kind: "ssh", host_id: "build", destination: "builder" }],
      connectableHostKeys: new Set(reason === "unavailable" ? [] : ["host:build"]),
      restartingDaemon: reason === "restarting",
    }, actions), COMMAND_IDS.addExistingSession);
    const args = { target_key: reason === "missing" ? "host:removed" : "host:build" };
    expect(command.isEnabled?.(args)).toBe(false);
    command.run(args);
    if (reason === "restarting") {
      command.run({ target_key: "local" });
      command.run();
    }
    expect(actions.showAddExistingSession).not.toHaveBeenCalled();
  });

  it("closes exactly the targeted shell or task even when another task is active", () => {
    const { context, actions, sessions } = setup();
    const remote = { ...sessions[0], target: { kind: "ssh" as const, host_id: "build", destination: "builder" } };
    const [local_key, closing_key, busy_key] = context.tab_order;
    const remote_key = sessionKey(remote);
    const task_key = "task:local:build";
    const dispatcher = new CommandDispatcher();
    dispatcher.update(buildTerminalCommands({
      ...context, sessions: [...sessions, remote], activeSessionKey: task_key,
      tab_order: [...context.tab_order, task_key, remote_key],
      closingTabKeys: new Set([closing_key]), closingSessionKeys: new Set([busy_key]),
    }, actions), true, vi.fn());
    const close = COMMAND_IDS.disconnect;
    for (const tab_key of [closing_key, busy_key, "", "gone"]) {
      expect(dispatcher.execute(close, { tab_key })).toBe(false);
    }
    expect(dispatcher.execute(close, { tab_key: remote_key })).toBe(true);
    expect(dispatcher.execute(close, { session_key: local_key })).toBe(true);
    expect(dispatcher.execute(close)).toBe(true);
    expect(actions.closeTab.mock.calls).toEqual([[remote_key], [local_key], [task_key]]);
    expect(actions.requestCloseSession).not.toHaveBeenCalled();
  });

  it("keeps session commands available without enabling input on an exited primary", () => {
    const { context, actions, sessions } = setup();
    const commands = buildTerminalCommands({ ...context, phase: "ended", sessionPhase: "attached" }, actions);
    expect(findCommand(commands, COMMAND_IDS.disconnect).enabled).toBe(true);
    expect(findCommand(commands, sessionSwitchCommandId(sessions[0])).detail).toBe("Current session");
    expect(findCommand(commands, COMMAND_IDS.toggleInput).enabled).toBe(false);
    expect(findCommand(commands, COMMAND_IDS.reconnect).enabled).toBe(false);
  });

  it.each(["connecting", "reconnecting", "disconnected"] as const)("leaves recovery to the surviving pane while %s", (sessionPhase) => {
    const { context, actions, sessions } = setup();
    const commands = buildTerminalCommands({ ...context, phase: "ended", sessionPhase }, actions);
    expect(findCommand(commands, sessionSwitchCommandId(sessions[0]))).toMatchObject({
      enabled: false, detail: sessionPhase === "disconnected" ? "Disconnected" : "Attaching…",
    });
    expect(findCommand(commands, COMMAND_IDS.reconnect).enabled).toBe(false);
  });

  it("lets the selected view restore its pane without a second focus on the primary renderer", () => {
    const { commands, sessions } = setup();
    for (const id of [COMMAND_IDS.selectSession, COMMAND_IDS.focus, sessionSwitchCommandId(sessions[1])]) {
      expect(findCommand(commands, id).focusTerminalAfterRun).toBe(false);
    }
  });

  it.each([
    ["available", "Take Resize Control", true, true],
    ["owned", "Release Resize Control", true, false],
    ["held_elsewhere", "Take Resize Control", true, true],
    ["unavailable", "Take Resize Control", false, true],
  ] as const)("separates manual control from auto resize when control is %s", (status, title, enabled, acquire) => {
    const { context, actions } = setup();
    const commands = buildTerminalCommands({ ...context, resizeControlStatus: status }, actions);
    const control = findCommand(commands, COMMAND_IDS.toggleResizeControl);
    expect(control).toMatchObject({ title, enabled, focusTerminalAfterRun: false });
    if (enabled) {
      control.run();
      expect(actions.requestResizeControl).toHaveBeenCalledExactlyOnceWith(acquire);
      expect(actions.toggleResizeWithWindow).not.toHaveBeenCalled();
    }
    expect(findCommand(commands, COMMAND_IDS.toggleResize)).toMatchObject({
      enabled: status === "available" || status === "owned", focusTerminalAfterRun: false,
    });
  });
  it.each(["available", "owned"] as const)("preserves the menu action and its target when control becomes %s", (status) => {
    const { context, actions } = setup();
    const control = findCommand(buildTerminalCommands({ ...context, resizeControlStatus: status }, actions), COMMAND_IDS.toggleResizeControl);
    const acquire = status === "available";
    control.run({ session_key: "other", acquire_resize_control: acquire });
    control.run({ acquire_resize_control: !acquire });
    expect(actions.requestResizeControl).not.toHaveBeenCalled();
    control.run({ session_key: context.activeSessionKey!, acquire_resize_control: acquire });
    expect(actions.requestResizeControl).toHaveBeenCalledExactlyOnceWith(acquire);
  });

  it.each(["first", null])("offers the host picker when %s is active and an SSH target is available", (activeSessionId) => {
    const { actions, context } = setup(activeSessionId);
    const commands = buildTerminalCommands({ ...context, targets: [
      { kind: "local" }, { kind: "ssh", host_id: "ssh-config:build", destination: "build" },
    ] }, actions);
    const command = findCommand(commands, COMMAND_IDS.connectHost);
    expect(command).toMatchObject({ title: "Connect Host", enabled: true, focusTerminalAfterRun: false });
    expect(command.isEnabled?.({})).toBe(true);
    command.run();
    expect(actions.showConnectHost).toHaveBeenCalledOnce();
    expect(actions.connectHost).not.toHaveBeenCalled();
  });

  it("connects an explicitly selected host directly without opening the picker", () => {
    const { actions, context } = setup();
    const target: ConnectionTarget = { kind: "ssh", host_id: "build", destination: "build.example" };
    const command = findCommand(buildTerminalCommands({ ...context, targets: [target] }, actions), COMMAND_IDS.connectHost);
    expect(command.isEnabled?.({ target_key: "host:build" })).toBe(true);
    command.run({ target_key: "host:build" });
    expect(actions.connectHost).toHaveBeenCalledExactlyOnceWith(target);
    expect(actions.showConnectHost).not.toHaveBeenCalled();
  });

  it("disables the picker when all targets are local or unavailable", () => {
    const { actions, context } = setup();
    const command = findCommand(buildTerminalCommands({ ...context, targets: [
      { kind: "local" }, { kind: "ssh", host_id: "missing", destination: "missing", unavailable: "SSH alias is missing." },
    ] }, actions), COMMAND_IDS.connectHost);
    expect(command.enabled).toBe(false);
    expect(command.isEnabled?.({})).toBe(false);
    command.run();
    expect(actions.showConnectHost).not.toHaveBeenCalled();
    expect(actions.connectHost).not.toHaveBeenCalled();
  });

  it.each([true, false])("uses saved host availability instead of a stale method snapshot (connectable: %s)", (connectable) => {
    const { actions, context } = setup();
    const target: ConnectionTarget = {
      kind: "ssh", host_id: "build", destination: "build.example",
      ...(connectable ? { unavailable: "The preferred SSH alias is missing." } : {}),
    };
    const command = findCommand(buildTerminalCommands({
      ...context,
      targets: [target],
      connectableHostKeys: new Set(connectable ? ["host:build"] : []),
    }, actions), COMMAND_IDS.connectHost);
    expect(command.enabled).toBe(connectable);
    expect(command.isEnabled?.({ target_key: "host:build" })).toBe(connectable);
    command.run();
    command.run({ target_key: "host:build" });
    expect(actions.showConnectHost).toHaveBeenCalledTimes(connectable ? 1 : 0);
    expect(actions.connectHost).toHaveBeenCalledTimes(connectable ? 1 : 0);
    if (connectable) expect(actions.connectHost).toHaveBeenCalledWith(target);
  });

  it.each(["local", "host:missing", "host:unknown"])("does not connect an unusable explicit target %s or fall back to the picker", (target_key) => {
    const { actions, context } = setup();
    const command = findCommand(buildTerminalCommands({ ...context, targets: [
      { kind: "local" },
      { kind: "ssh", host_id: "available", destination: "available" },
      { kind: "ssh", host_id: "missing", destination: "missing", unavailable: "SSH alias is missing." },
    ] }, actions), COMMAND_IDS.connectHost);
    expect(command.enabled).toBe(true);
    expect(command.isEnabled?.({ target_key })).toBe(false);
    command.run({ target_key });
    expect(actions.connectHost).not.toHaveBeenCalled();
    expect(actions.showConnectHost).not.toHaveBeenCalled();
  });

  it.each(["confirmation", "restarting"])("blocks host picking and explicit connection during daemon restart %s", (phase) => {
    const { actions, context } = setup();
    const command = findCommand(buildTerminalCommands({
      ...context,
      targets: [{ kind: "ssh", host_id: "build", destination: "build" }],
      connectableHostKeys: new Set(["host:build"]),
      daemonRestartConfirmationPending: phase === "confirmation",
      restartingDaemon: phase === "restarting",
    }, actions), COMMAND_IDS.connectHost);
    expect(command.enabled).toBe(false);
    expect(command.isEnabled?.({ target_key: "host:build" })).toBe(false);
    command.run();
    command.run({ target_key: "host:build" });
    expect(actions.showConnectHost).not.toHaveBeenCalled();
    expect(actions.connectHost).not.toHaveBeenCalled();
  });

  it("opens the separate routed-host setup action", () => {
    const { actions, commands } = setup();
    findCommand(commands, COMMAND_IDS.addRoutedHost).run();
    expect(actions.showAddRoutedHost).toHaveBeenCalledOnce();
    expect(actions.showAddHost).not.toHaveBeenCalled();
  });

  it("opens new-shell quick input without refocusing the terminal", () => {
    const { actions, commands } = setup();
    const command = findCommand(commands, COMMAND_IDS.newShell);
    expect(command.focusTerminalAfterRun).toBe(false);
    expect(command.keybinding).toEqual({
      code: "KeyN",
      primary: true,
      shift: true,
    });
    command.run();
    expect(actions.showNewShell).toHaveBeenCalledExactlyOnceWith({});
    command.run({ target_key: "local" });
    expect(actions.showNewShell).toHaveBeenLastCalledWith({ target: { kind: "local" } });
  });

  it("rechecks the source tab before opening its host without a directory", () => {
    const { actions, context, sessions } = setup("first", "other", null);
    const tab_key = sessionKey(sessions[0]);
    const command = findCommand(buildTerminalCommands({
      ...context, tabLaunchSource: { kind: "host", origin: "live", tab_key, host: "Local" }, sessionDirectory: () => "/stale",
    }, actions), COMMAND_IDS.newShell);
    for (const args of [{ tab_key: sessionKey(sessions[1]) }, { tab_key, session_key: tab_key }, { tab_key, target_key: "local" }]) {
      expect(command.isEnabled?.(args)).toBe(false);
      command.run(args);
    }
    expect(command.isEnabled?.({ tab_key })).toBe(true);
    command.run({ tab_key });
    expect(actions.showNewShell).toHaveBeenCalledExactlyOnceWith({ target: sessions[0].target, after_tab_key: tab_key });
  });

  it("never falls back to a generic shell or the active folder for an invalid session request", () => {
    const { actions, context, sessions } = setup();
    const session_key = sessionKey(sessions[1]);
    const command = findCommand(buildTerminalCommands({
      ...context, sessionDirectory: (item) => item === sessions[1] ? "/second" : undefined,
    }, actions), COMMAND_IDS.newShell);
    expect(command.isEnabled?.({ session_key })).toBe(true);
    expect(command.isEnabled?.({ session_key: "gone" })).toBe(false);
    expect(command.isEnabled?.({ session_key: sessionKey(sessions[2]) })).toBe(false);
    expect(command.isEnabled?.({ session_key, target_key: "local" })).toBe(false);
    command.run({ session_key: "gone" });
    command.run({ session_key: sessionKey(sessions[2]) });
    command.run({ session_key, target_key: "local" });
    expect(actions.showNewShell).not.toHaveBeenCalled();
    command.run({ session_key });
    expect(actions.showNewShell).toHaveBeenCalledExactlyOnceWith({
      target: sessions[1].target, directory: "/second", after_tab_key: session_key,
    });
  });

  it("uses only the saved tab's host and rejects stale or busy launch requests", () => {
    const { actions, context, sessions } = setup("first", "other", null, ["first"], "idle", null);
    const tab_key = sessionKey(sessions[0]);
    const saved = { ...context, tabLaunchSource: { kind: "host", origin: "saved", tab_key, host: "Local" } as const,
      sessionDirectory: () => "/unrelated" };
    for (const blocked of [
      { phase: "connecting" as const }, { attachmentSessionKey: tab_key }, { tab_order: [] },
      { sessions: [{ ...sessions[0], status: "missing" as const }] },
      { sessions: [{ ...sessions[0], status: "exited" as const }] },
      { creating: true }, { newShellOpen: true }, { restartingDaemon: true },
      { daemonRestartConfirmationPending: true }, { closingSessionKeys: new Set([tab_key]) },
      { closingTabKeys: new Set([tab_key]) },
    ]) {
      const commands = buildTerminalCommands({ ...saved, ...blocked }, actions);
      const tab = findCommand(commands, COMMAND_IDS.newTab);
      expect(tab.enabled).toBe(false);
      tab.run();
      const shell = findCommand(commands, COMMAND_IDS.newShell);
      expect(shell.isEnabled?.({ tab_key })).toBe(false);
      shell.run({ tab_key });
    }
    expect(actions.showNewShell).not.toHaveBeenCalled();
    const tab = findCommand(buildTerminalCommands(saved, actions), COMMAND_IDS.newTab);
    expect(tab.enabled).toBe(true);
    tab.run();
    expect(actions.showNewShell).toHaveBeenCalledExactlyOnceWith({ target: sessions[0].target, after_tab_key: tab_key });
    expect(actions.openShellTab).not.toHaveBeenCalled();
  });

  it("keeps shell creation and session guards when launching from a saved folder", () => {
    const { actions, context, sessions } = setup("second", "other", null);
    const session_key = sessionKey(sessions[1]);
    const dispatcher = new CommandDispatcher();
    for (const blocked of [
      { creating: true }, { newShellOpen: true }, { restartingDaemon: true },
      { daemonRestartConfirmationPending: true }, { closingSessionKeys: new Set([session_key]) },
      { closingTabKeys: new Set([session_key]) },
    ]) {
      dispatcher.update(buildTerminalCommands({
        ...context, sessionDirectory: () => "/second", ...blocked,
        tabLaunchSource: { kind: "folder", origin: "saved", session_key, host: "Local", display: "~/second" },
      }, actions), true, vi.fn());
      expect(dispatcher.execute(COMMAND_IDS.newShell, { session_key })).toBe(false);
      expect(dispatcher.execute(COMMAND_IDS.newTab)).toBe(false);
    }
    expect(actions.showNewShell).not.toHaveBeenCalled();
    expect(actions.openShellTab).not.toHaveBeenCalled();
  });

  it("does not open a generic chooser or start a shell for a stale New Tab target", () => {
    const { actions, context, sessions } = setup("first", "other", null);
    const other = sessionKey(sessions[1]);
    for (const source of [
      { kind: "empty" },
      { kind: "host", origin: "live", tab_key: other, host: "Local" },
      { kind: "host", origin: "saved", tab_key: other, host: "Local" },
      { kind: "folder", origin: "saved", session_key: other, host: "Local", display: "~/second" },
    ] as const) {
      const command = findCommand(buildTerminalCommands({
        ...context, tabLaunchSource: source, sessionDirectory: () => "/second",
      }, actions), COMMAND_IDS.newTab);
      expect(command.enabled).toBe(false);
      command.run();
    }
    expect(actions.showNewShell).not.toHaveBeenCalled();
    expect(actions.openShellTab).not.toHaveBeenCalled();
  });

  it("only browses tabs with unseen output when navigation is available", () => {
    const { actions, context } = setup();
    const id = COMMAND_IDS.nextUnseenTab;
    const empty = findCommand(buildTerminalCommands(context, actions), id);
    expect(empty.enabled).toBe(false);
    expect(empty.disabledReason).toBe("No tabs have unseen output.");
    const active = { ...context, unseen_output_keys: new Set([context.tab_order[1]]) };
    const jump = findCommand(buildTerminalCommands(active, actions), id);
    expect(jump.enabled).toBe(true);
    expect(jump.focusTerminalAfterRun).toBe(false);
    jump.run();
    expect(actions.browseAdjacentTab).toHaveBeenCalledExactlyOnceWith(1, active.unseen_output_keys);
    expect(actions.selectSession).not.toHaveBeenCalled();
    expect(findCommand(buildTerminalCommands({ ...active, restartingDaemon: true }, actions), id).enabled).toBe(false);
  });

  it("browses mixed tabs without invoking session activation or forcing terminal focus", () => {
    const { actions, context } = setup();
    const mixed = { ...context, tab_order: [context.tab_order[0], "task:local:build"] };
    const commands = buildTerminalCommands(mixed, actions);
    for (const id of [COMMAND_IDS.nextTab, COMMAND_IDS.previousTab]) {
      const command = findCommand(commands, id);
      expect(command.enabled).toBe(true);
      expect(command.focusTerminalAfterRun).toBe(false);
      command.run();
      expect(findCommand(buildTerminalCommands({ ...mixed, restartingDaemon: true }, actions), id).enabled).toBe(false);
      expect(findCommand(buildTerminalCommands({ ...mixed, tab_order: ["one"] }, actions), id).enabled).toBe(false);
    }
    expect(actions.browseAdjacentTab.mock.calls).toEqual([[1], [-1]]);
    expect(actions.selectSession).not.toHaveBeenCalled();
  });

  it("keeps numbered positions stable and disables navigation with no available destination", () => {
    const { context, actions } = setup();
    const [, closing, terminating] = context.tab_order;
    const busy = {
      ...context, closingTabKeys: new Set([closing]), closingSessionKeys: new Set([terminating]),
      unseen_output_keys: new Set([closing, terminating]),
    };
    const commands = buildTerminalCommands(busy, actions);
    for (const id of [COMMAND_IDS.nextTab, COMMAND_IDS.previousTab, COMMAND_IDS.nextUnseenTab,
      NUMBERED_TAB_COMMAND_IDS[1], NUMBERED_TAB_COMMAND_IDS[2]]) {
      expect(findCommand(commands, id).enabled).toBe(false);
    }
    const restored = buildTerminalCommands({ ...busy, closingSessionKeys: new Set() }, actions);
    expect(findCommand(restored, COMMAND_IDS.nextUnseenTab).enabled).toBe(true);
    expect(findCommand(restored, NUMBERED_TAB_COMMAND_IDS[1]).enabled).toBe(false);
    expect(findCommand(restored, NUMBERED_TAB_COMMAND_IDS[2]).enabled).toBe(true);
  });

  it("exposes all nine positions to settings but only enables occupied positions", () => {
    const { actions, context } = setup();
    const order = ["task:local:build", ...context.tab_order];
    const commands = buildTerminalCommands({ ...context, tab_order: order }, actions);
    const dispatcher = new CommandDispatcher();
    dispatcher.update(commands, true, vi.fn());
    const effective = dispatcher.effectiveCommands().map(({ id }) => id);
    const restarting = buildTerminalCommands({ ...context, restartingDaemon: true, tab_order: order }, actions);
    NUMBERED_TAB_COMMAND_IDS.forEach((id, index) => {
      const command = findCommand(commands, id);
      expect(command).toMatchObject({
        title: `Switch to Tab ${index + 1}`, visibleInPalette: false, focusTerminalAfterRun: false,
        enabled: index < order.length,
      });
      expect(findCommand(restarting, id).enabled).toBe(false);
      expect(effective.includes(id)).toBe(index < order.length);
      if (command.enabled) command.run();
    });
    expect(actions.browseTabAt.mock.calls).toEqual([[0], [1], [2], [3]]);
    expect(actions.selectSession).not.toHaveBeenCalled();
  });

  it.each(["missing", "exited"] as const)("blocks termination of a %s session without blocking local cleanup", (status) => {
    const { context, sessions, actions } = setup();
    sessions[0].status = status;
    const commands = buildTerminalCommands(context, actions);
    const dispatcher = new CommandDispatcher();
    dispatcher.update(commands, true, vi.fn());
    const ended = { session_key: sessionKey(sessions[0]) };
    const live = { session_key: sessionKey(sessions[1]) };
    expect(findCommand(commands, COMMAND_IDS.close).enabled).toBe(false);
    expect(dispatcher.canExecute(COMMAND_IDS.close)).toBe(false);
    expect(dispatcher.canExecute(COMMAND_IDS.close, ended)).toBe(false);
    expect(dispatcher.canExecute(COMMAND_IDS.close, live)).toBe(true);
    expect(dispatcher.canExecute(COMMAND_IDS.disconnect, ended)).toBe(true);
    expect(dispatcher.canExecute(COMMAND_IDS.forgetSession, ended)).toBe(true);
    const pending = buildTerminalCommands({
      ...context, activeSessionKey: live.session_key, pendingCloseSessionKey: ended.session_key,
    }, actions);
    dispatcher.update(pending, true, vi.fn());
    expect(dispatcher.canExecute(COMMAND_IDS.close, live)).toBe(false);
    findCommand(pending, COMMAND_IDS.close).run(live);
    expect(actions.requestCloseSession).not.toHaveBeenCalled();
    expect(actions.confirmCloseSession).not.toHaveBeenCalled();
  });

  it.each(["unknown", "unreachable"] as const)("keeps termination available when status is %s", (status) => {
    const { context, sessions, actions } = setup();
    sessions[0].status = status;
    const close = findCommand(buildTerminalCommands(context, actions), COMMAND_IDS.close);
    expect(close.enabled).toBe(true);
    close.run();
    expect(actions.requestCloseSession).toHaveBeenCalledWith(sessions[0]);
  });

  it("uses the existing confirmation flow for close", () => {
    const { sessions, actions, commands } = setup("second");

    const close = findCommand(commands, COMMAND_IDS.close);
    expect(close.enabled).toBe(true);
    expect(close.focusTerminalAfterRun).toBe(false);
    close.run();

    expect(actions.requestCloseSession).toHaveBeenCalledWith(sessions[1]);
    expect(actions.confirmCloseSession).not.toHaveBeenCalled();
  });

  it.each(["first", "second", null])(
    "confirms the pending session while %s is active",
    (activeSessionId) => {
      const { sessions, actions, commands } = setup(
        activeSessionId,
        "macos",
        "/work/ctmux",
        ["first", "second", "third"],
        "attached",
        "second",
        "second",
      );

      const close = findCommand(commands, COMMAND_IDS.close);
      expect(close).toMatchObject({
        title: "Confirm Terminate Session",
        detail: "second",
        enabled: true,
      });

      close.run();
      expect(actions.confirmCloseSession).toHaveBeenCalledExactlyOnceWith(
        sessions[1],
      );
      expect(actions.requestCloseSession).not.toHaveBeenCalled();
    },
  );

  it("does not fall back to the active session when the pending session disappears", () => {
    const { actions, commands } = setup(
      "first",
      "macos",
      "/work/ctmux",
      undefined,
      "attached",
      "first",
      "missing",
    );
    const close = findCommand(commands, COMMAND_IDS.close);
    expect(close.enabled).toBe(false);
    close.run();
    expect(actions.confirmCloseSession).not.toHaveBeenCalled();
    expect(actions.requestCloseSession).not.toHaveBeenCalled();
  });

  it.each(["terminating", "closing a tab", "restart-confirmation", "restarting"])(
    "disables confirmation while its target is %s",
    (state) => {
      const { commands } = setup(
        "first",
        "macos",
        "/work/ctmux",
        undefined,
        "attached",
        "first",
        "second",
        state === "restart-confirmation",
        state === "restarting",
        "/work/ctmux",
        state === "terminating" ? ["second"] : [],
        state === "closing a tab" ? ["second"] : [],
      );
      expect(findCommand(commands, COMMAND_IDS.close).enabled).toBe(false);
    },
  );

  it.each(["attached", "disconnected"] as const)("guards only the tabs being closed while the active shell is %s", (phase) => {
    const { context, actions, sessions } = setup();
    const [first, second, third] = sessions.map(sessionKey);
    const commands = buildTerminalCommands({
      ...context, phase, closingTabKeys: new Set([first, second]), sessionDirectory: () => "/work",
    }, actions);
    const dispatcher = new CommandDispatcher();
    dispatcher.update(commands, true, vi.fn());
    for (const id of [COMMAND_IDS.selectSession, COMMAND_IDS.disconnect, COMMAND_IDS.close,
      COMMAND_IDS.forgetSession, COMMAND_IDS.newShell]) {
      expect(dispatcher.execute(id, { session_key: first })).toBe(false);
      expect(dispatcher.execute(id, { session_key: second })).toBe(false);
      expect(dispatcher.canExecute(id, { session_key: third })).toBe(true);
    }
    for (const id of [COMMAND_IDS.reconnect, COMMAND_IDS.newTab, COMMAND_IDS.toggleInput,
      COMMAND_IDS.toggleResize, COMMAND_IDS.toggleResizeControl]) {
      expect(dispatcher.execute(id)).toBe(false);
    }
    for (const closing of sessions.slice(0, 2)) {
      const id = sessionSwitchCommandId(closing);
      expect(dispatcher.execute(id)).toBe(false);
      findCommand(commands, id).run();
    }
    expect(actions.selectSession).not.toHaveBeenCalled();
    expect(dispatcher.execute(sessionSwitchCommandId(sessions[2]))).toBe(true);
    expect(actions.selectSession).toHaveBeenCalledExactlyOnceWith(sessions[2]);
  });

  it("does not let the active tab's in-flight operation disable a different pending close", () => {
    const { commands } = setup(
      "first",
      "macos",
      "/work/ctmux",
      undefined,
      "attached",
      "first",
      "second",
      false,
      false,
      "/work/ctmux",
      ["first"],
    );
    expect(findCommand(commands, COMMAND_IDS.close).enabled).toBe(true);
  });

  it("uses native macOS and terminal-safe cross-platform close shortcuts", () => {
    const macos = setup("first", "macos");
    const other = setup("first", "other");

    expect(findCommand(macos.commands, COMMAND_IDS.disconnect)).toMatchObject({
      title: "Close tab",
      focusTerminalAfterRun: false,
      keybinding: { code: "KeyW", primary: true, shift: false },
    });
    expect(findCommand(macos.commands, COMMAND_IDS.close)).toMatchObject({
      keybinding: { code: "KeyE", primary: true, shift: false },
    });
    expect(
      findCommand(other.commands, COMMAND_IDS.disconnect).keybinding,
    ).toEqual({
      code: "KeyW",
      primary: true,
      shift: true,
    });
    expect(findCommand(other.commands, COMMAND_IDS.close).keybinding).toEqual({
      code: "KeyE",
      primary: true,
      shift: true,
    });
  });

  it("opens a shell tab with the platform-specific shortcut", () => {
    const macos = setup("first", "macos");
    const other = setup("first", "other");

    const macosCommand = findCommand(macos.commands, COMMAND_IDS.newTab);
    const otherCommand = findCommand(other.commands, COMMAND_IDS.newTab);
    expect(macosCommand.keybinding).toEqual({
      code: "KeyT",
      primary: true,
      shift: false,
    });
    expect(otherCommand.keybinding).toEqual({
      code: "KeyT",
      primary: true,
      shift: true,
    });

    macosCommand.run();
    expect(macos.actions.openShellTab).toHaveBeenCalledOnce();
  });

  it("rechecks the session, view, split and exit state before opening a tab", () => {
    const { context, actions } = setup();
    const [session_key, other] = context.tab_order;
    const pane = { session_key, view_id: "grid", terminal_id: "right", ended: false };
    const retained = { ...pane, ended: true };
    const dispatcher = new CommandDispatcher();
    const id = COMMAND_IDS.newTab;
    function update(patch: Partial<typeof context>) {
      dispatcher.update(buildTerminalCommands({ ...context, focusedPane: pane, ...patch }, actions), true, vi.fn());
    }
    update({});
    expect(dispatcher.enabledCommand(id, { pane })?.detail).toBe("/work/ctmux");
    expect(dispatcher.execute(id, { pane: retained })).toBe(false);
    for (const patch of [
      { focusedPane: null }, { focusedPane: { ...pane, terminal_id: "left" } },
      { focusedPane: { ...pane, view_id: "other" } }, { focusedPane: { ...pane, session_key: other } },
      { creating: true }, { restartingDaemon: true },
      { tabLaunchSource: { kind: "host", origin: "live", tab_key: session_key, host: "Local" } as const },
    ]) {
      update(patch);
      expect(dispatcher.enabledCommand(id, { pane })).toBeUndefined();
      expect(dispatcher.execute(id, { pane })).toBe(false);
    }
    expect(actions.openShellTab).not.toHaveBeenCalled();
    expect(actions.showNewShell).not.toHaveBeenCalled();
    update({});
    expect(dispatcher.execute(id, { pane })).toBe(true);
    expect(actions.openShellTab).toHaveBeenCalledOnce();
    update({
      tabLaunchSource: { kind: "folder", origin: "ended", display: "~/last", host: "Local", session_key },
      sessionDirectory: () => "/last", phase: "ended",
    });
    expect(dispatcher.execute(id, { pane })).toBe(false);
    expect(dispatcher.execute(id, { pane: retained })).toBe(true);
    expect(actions.showNewShell).toHaveBeenCalledExactlyOnceWith({
      target: { kind: "local" }, directory: "/last", after_tab_key: session_key,
    });
    expect(actions.openShellTab).toHaveBeenCalledOnce();
  });

  it("requires an available launch source before opening a tab", () => {
    const { commands } = setup("first", "macos", null);
    const command = findCommand(commands, COMMAND_IDS.newTab);

    expect(command.enabled).toBe(false);
    expect(command.disabledReason).toContain("working directory");
  });

  it("publishes one dynamic switch command per session", () => {
    const { sessions, commands } = setup("second");
    const switchCommands = commands.filter((command) =>
      command.id.startsWith("session.switch."),
    );

    expect(switchCommands).toHaveLength(3);
    expect(
      switchCommands.find(
        ({ id }) => id === sessionSwitchCommandId(sessions[1]),
      )?.enabled,
    ).toBe(false);
  });

  it("keeps a selected session retryable after its attachment fails", () => {
    const { sessions, commands } = setup(
      "second",
      "macos",
      "/work/ctmux",
      ["first", "second"],
      "error",
      "second",
    );

    const retry = findCommand(commands, sessionSwitchCommandId(sessions[1]));
    expect(retry).toMatchObject({
      title: "Reconnect to second",
      detail: "Retry attachment",
      enabled: true,
    });
  });

  it("describes offline selection instead of offering an attachment retry for a paused host", () => {
    const { actions, context } = setup();
    const remote: SessionSummary = {
      ...session("build"), target: { kind: "ssh", host_id: "remote", destination: "remote.invalid" },
    };
    const commands = buildTerminalCommands({
      ...context, isHostPaused: (target) => target.kind === "ssh",
      sessions: [remote], activeSessionKey: sessionKey(remote), attachmentSessionKey: null, phase: "idle",
    }, actions);
    expect(findCommand(commands, COMMAND_IDS.selectSession)).toMatchObject({ title: "Show Saved Session", enabled: true });
    expect(findCommand(commands, sessionSwitchCommandId(remote))).toMatchObject({
      title: "Switch to build", detail: expect.stringContaining("Disconnected manually"), enabled: false,
    });
  });

  it.each([false, true])("checks host availability before termination with confirmation pending=%s", (pending) => {
    const { actions, context } = setup();
    const remote: SessionSummary = {
      ...session("build"), target: { kind: "ssh", host_id: "remote", destination: "remote.invalid" },
    };
    const close = (paused: boolean) => findCommand(buildTerminalCommands({
      ...context, isHostPaused: () => paused, sessions: [remote], activeSessionKey: sessionKey(remote),
      pendingCloseSessionKey: pending ? sessionKey(remote) : null,
    }, actions), COMMAND_IDS.close);
    const blocked = close(true);
    expect(blocked).toMatchObject({ enabled: false, disabledReason: "Connect host first" });
    blocked.run();
    expect(actions.requestCloseSession).not.toHaveBeenCalled();
    expect(actions.confirmCloseSession).not.toHaveBeenCalled();
    const available = close(false);
    expect(available.enabled).toBe(true);
    available.run();
    expect(pending ? actions.confirmCloseSession : actions.requestCloseSession).toHaveBeenCalledExactlyOnceWith(remote);
  });

  it("keeps a selected tab attachable when no attachment exists", () => {
    const { sessions, commands } = setup(
      "second",
      "macos",
      "/work/ctmux",
      ["first", "second"],
      "idle",
      null,
    );

    expect(
      findCommand(commands, sessionSwitchCommandId(sessions[1])),
    ).toMatchObject({
      title: "Attach to second",
      detail: "Retry attachment",
      enabled: true,
    });
  });

  it("does not start another attachment for a selected connecting tab", () => {
    const { sessions, commands } = setup(
      "second",
      "macos",
      "/work/ctmux",
      ["first", "second"],
      "connecting",
      "second",
    );

    const connecting = findCommand(
      commands,
      sessionSwitchCommandId(sessions[1]),
    );
    expect(connecting).toMatchObject({
      detail: "Attaching…",
      enabled: false,
    });
  });

  it("does not expose controls for an attachment behind another selected tab", () => {
    const { commands } = setup(
      "second",
      "macos",
      "/work/ctmux",
      ["first", "second"],
      "attached",
      "first",
    );

    expect(findCommand(commands, COMMAND_IDS.toggleInput).enabled).toBe(false);
    expect(findCommand(commands, COMMAND_IDS.toggleResize).enabled).toBe(false);
    expect(findCommand(commands, COMMAND_IDS.toggleResizeControl).enabled).toBe(false);
    expect(findCommand(commands, COMMAND_IDS.reconnect).enabled).toBe(false);
  });

  it("allows an explicit reconnect while an automatic retry is waiting", () => {
    const { commands, actions } = setup("first", "macos", "/work/ctmux", ["first"], "retry_wait");
    const reconnect = findCommand(commands, COMMAND_IDS.reconnect);
    expect(reconnect.enabled).toBe(true);
    reconnect.run();
    expect(actions.reconnect).toHaveBeenCalledOnce();
  });

  it("does not expose disabled session actions without an active session", () => {
    const { commands } = setup(null);

    expect(findCommand(commands, COMMAND_IDS.disconnect).enabled).toBe(false);
    expect(findCommand(commands, COMMAND_IDS.close).enabled).toBe(false);
  });

  it("stages a destructive daemon restart without a shortcut", () => {
    const initial = setup();
    const restart = findCommand(initial.commands, COMMAND_IDS.restartDaemon);

    expect(restart).toMatchObject({
      category: "Daemon",
      title: "Restart ctmuxd",
      keepPaletteOpen: false,
      focusTerminalAfterRun: false,
    });
    expect(restart.keybinding).toBeUndefined();
    restart.run();
    expect(initial.actions.requestDaemonRestart).toHaveBeenCalledOnce();

    const confirmation = setup(
      "first",
      "macos",
      "/work/ctmux",
      ["first", "second", "third"],
      "attached",
      "first",
      null,
      true,
    );
    const confirm = findCommand(
      confirmation.commands,
      COMMAND_IDS.restartDaemon,
    );

    expect(confirm).toMatchObject({
      title: "Restart ctmuxd",
      enabled: false,
      keepPaletteOpen: false,
    });
    expect(
      findCommand(confirmation.commands, COMMAND_IDS.newShell).enabled,
    ).toBe(false);
    expect(confirmation.actions.requestDaemonRestart).not.toHaveBeenCalled();
  });
});
