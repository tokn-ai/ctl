// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import type {
  ConnectionTarget,
  HostConnectionStatus,
  HostReachabilityObservation,
  ManagedTask,
  SessionSummary,
  ShellStateSummary,
} from "../../lib/types";
import { sessionKey, targetKey } from "../../features/targets/targets";
import { useSidebarOrder } from "../../features/sessions/sidebarOrder";
import { TabActivityContext, TabActivityStore } from "../../features/terminal/TabActivityContext";
import { hostFromTarget } from "../../features/workspace/workspaceModel";
import { hostColor } from "../../features/workspace/hostColor";
import { TAILSCALE_UNAVAILABLE } from "../../features/workspace/tailscaleProjection";
import { errorDetails } from "../../lib/errors";
import { initialAttachmentState } from "../../features/attachment/attachmentState";
import { SessionSidebar as OrderedSidebar } from "./SessionSidebar";

const session: SessionSummary = {
  target: { kind: "local" },
  session_id: "first",
  name: "first",
  status: "running",
  terminal_size: {
    columns: 80,
    rows: 24,
    pixel_width: null,
    pixel_height: null,
  },
  next_sequence: "0",
};

const secondSession: SessionSummary = {
  ...session,
  session_id: "second",
  name: "second",
};

const listedOnlySession: SessionSummary = {
  ...session,
  session_id: "listed-only",
  name: "listed-only",
};

const shellState: ShellStateSummary = {
  shell_type: "zsh",
  cwd: "/workspace/project/apps/desktop",
  running_command: "cargo test -p ctmux-app",
  prompt_phase: "running",
  tui_hint: "inline",
  revision: "1",
  observed_sequence: "1",
};

const remoteHost: ConnectionTarget = {
  kind: "ssh",
  host_id: "build",
  host_name: "Build machine",
  destination: "build-host",
  remote_info: { remote_id: "remote-1", agent_version: "0.1.0" },
};

const collapsed_hosts_key = "ctmux.desktop.collapsed_hosts";

type SidebarProps = Omit<Parameters<typeof OrderedSidebar>[0], "ordering">;

function SessionSidebar(props: SidebarProps) {
  const ordering = useSidebarOrder();
  return <OrderedSidebar {...props} ordering={ordering} />;
}

function renderHostConnection(
  connection?: HostConnectionStatus,
  overrides: Partial<SidebarProps> = {},
  activities?: TabActivityStore,
) {
  const props = {
    targets: [session.target, remoteHost],
    targetErrors: new Map(),
    hostConnections: connection ? new Map([["build", connection]]) : undefined,
    sessions: [{ ...session, target: remoteHost }],
    shellStates: new Map(),
    selectedSessionKey: null,
    openTabKeys: new Set<string>(),
    loading: false,
    creating: false,
    closingSessionKeys: new Set<string>(),
    closingTabKeys: new Set<string>(),
    onRefresh: vi.fn(),
    onSelect: vi.fn(),
    onNewShell: vi.fn(),
    onDisconnect: vi.fn(),
    onRequestClose: vi.fn(),
    onAddHost: vi.fn(),
    onConnectHost: vi.fn(),
    onDisconnectHost: vi.fn(),
    onAddExisting: vi.fn(),
    onForget: vi.fn(),
    can_rename: vi.fn(() => true),
    on_rename: vi.fn(),
    ...overrides,
  };
  const { rerender } = render(<SessionSidebar {...props} />, {
    wrapper: activities && (({ children }) => <TabActivityContext value={activities}>{children}</TabActivityContext>),
  });
  return {
    ...props,
    update: (changes: Partial<SidebarProps>) => rerender(<SessionSidebar {...props} {...changes} />),
  };
}

function openHostActions(host = "Build machine") {
  const name = `Host actions for ${host}`;
  fireEvent.click(screen.getByRole("button", { name }));
  return within(screen.getByRole("menu", { name }));
}

function openHeadingActions() {
  const name = "Add or manage sessions";
  const trigger = screen.getByRole("button", { name });
  if (trigger.getAttribute("aria-expanded") !== "true") fireEvent.click(trigger);
  return within(screen.getByRole("menu", { name }));
}

function mockListResizeObserver() {
  let resized: () => void;
  vi.stubGlobal("ResizeObserver", class {
    constructor(private callback: () => void) {}
    observe(element: Element) {
      if (element.matches(".session-list")) resized = this.callback;
    }
    disconnect() {}
  });
  return () => act(() => resized());
}

function listGeometry(height = 120) {
  const list = document.querySelector<HTMLElement>(".session-list")!;
  list.getBoundingClientRect = () => new DOMRect(10, 24, 220, height);
  return {
    list,
    place(element: Element, top: number, row_height = 40) {
      element.getBoundingClientRect = () => new DOMRect(10, 24 + top - list.scrollTop, 220, row_height);
    },
    pinHostHeader(group: Element, header_height: number) {
      const header = group.querySelector(".host-group-header")!;
      header.getBoundingClientRect = () => new DOMRect(10, 24, 220, header_height);
    },
    resize(next_height: number) {
      height = next_height;
    },
  };
}

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  localStorage.removeItem(collapsed_hosts_key);
  localStorage.removeItem("ctmux.desktop.sidebar_order");
});

it("keeps a session refresh error beside remembered data with a local retry", async () => {
  const on_retry = vi.fn();
  const user = userEvent.setup();
  renderHostConnection(undefined, { list_error: "Session service unavailable", on_retry });
  expect(screen.getByRole("alert").textContent).toContain("Showing the last successful check.");
  expect(screen.getByRole("button", { name: "Shell — first" })).toBeTruthy();
  await user.click(screen.getByRole("button", { name: "Retry session list" }));
  expect(on_retry).toHaveBeenCalledOnce();
});

describe("SessionSidebar", () => {
  describe("sidebar reordering", () => {
    function sidebar(remote_state: "expanded" | "collapsed" | "empty" = "expanded") {
      vi.stubGlobal("PointerEvent", class extends MouseEvent {
        readonly pointerId = 7;
        readonly pointerType = "mouse";
        readonly isPrimary = true;
      });
      const remote_session = { ...session, target: remoteHost, name: "remote" };
      const props = renderHostConnection(undefined, {
        sessions: [session, secondSession, ...(remote_state === "empty" ? [] : [remote_session])],
        selectedSessionKey: sessionKey(session), on_return_to_tab: vi.fn(),
      });
      if (remote_state === "collapsed") fireEvent.click(screen.getByRole("button", { name: "Collapse Build machine" }));
      const { list, place } = listGeometry(300);
      const groups = () => [...list.querySelectorAll<HTMLElement>(".host-group")];
      let top = 0;
      for (const group of groups()) {
        const children = group.querySelector<HTMLElement>(".host-group-children");
        const rows = children && !children.hidden ? [...children.children] : [];
        place(group, top, 32 + rows.length * 40);
        place(group.querySelector(".host-group-header")!, top, 32);
        place(group.querySelector(".host-group-label, .host-group-toggle")!, top, 32);
        top += 32;
        if (children) place(children, top, rows.length * 40);
        for (const row of rows) {
          place(row, top);
          place(row.querySelector(".session-select")!, top);
          top += 40;
        }
      }
      const local = screen.getByRole("region", { name: "local sessions" });
      const remote = screen.getByRole("region", { name: "Build machine sessions" });
      return {
        ...props, list, groups, local, remote,
        first: screen.getByRole("button", { name: "Shell — first" }),
        second: screen.getByRole("button", { name: "Shell — second" }),
        localRows: () => [...local.querySelectorAll(".session-select")],
      };
    }

    const point = (target: Element) => ({ button: 0, clientX: 110, clientY: target.getBoundingClientRect().top + 8 });

    function drag(source: HTMLElement, target: Element) {
      fireEvent.pointerDown(source, point(source));
      fireEvent.pointerMove(source, point(target));
    }

    function drop(source: HTMLElement, target: Element) {
      fireEvent.pointerUp(source, point(target));
      fireEvent.click(source, { detail: 1 });
    }

    it("previews a session move and commits it on release without opening the tab", () => {
      const { first, second, localRows, onSelect } = sidebar();
      Object.assign(second, { setPointerCapture: vi.fn(), hasPointerCapture: () => true, releasePointerCapture: vi.fn() });
      drag(second, first);
      expect(second.setPointerCapture).toHaveBeenCalledWith(7);
      expect(first.closest(".session-row")?.getAttribute("data-drop-placement")).toBe("before");
      expect(localRows()).toEqual([first, second]);
      drop(second, first);
      expect(second.releasePointerCapture).toHaveBeenCalledWith(7);
      expect(localRows()).toEqual([second, first]);
      expect(first.getAttribute("aria-current")).toBe("true");
      expect(onSelect).not.toHaveBeenCalled();
    });

    it("keeps typing focus when a drag moves the active row outside the viewport", () => {
      const { first, second, localRows, remote, list } = sidebar("empty");
      render(<div className="terminal-container"><textarea aria-label="Typing pane" /></div>);
      const input = screen.getByLabelText("Typing pane");
      input.focus();
      expect(fireEvent.mouseDown(remote.querySelector(".host-group-label")!, { button: 0 })).toBe(false);
      expect(fireEvent.mouseDown(second, { button: 0 })).toBe(false);
      listGeometry(70);
      const active = first.closest(".session-row")!;
      active.getBoundingClientRect = () => new DOMRect(10, localRows()[0] === first ? 56 : 96, 220, 40);
      drag(second, first);
      drop(second, first);
      expect(document.activeElement).toBe(input);
      expect(list.scrollTop).toBe(0);
      expect(screen.getByRole("button", { name: "Show active session below · first" })).toBeTruthy();
    });

    it("scrolls vertically at the edge, then cancels when the source disappears", () => {
      const { first, list, update } = sidebar();
      listGeometry(100);
      Object.defineProperties(list, { scrollHeight: { value: 190 }, clientHeight: { value: 100 } });
      let frame: FrameRequestCallback | undefined;
      vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => { frame = callback; return 1; });
      const cancel = vi.fn();
      vi.stubGlobal("cancelAnimationFrame", cancel);
      fireEvent.pointerDown(first, point(first));
      fireEvent.pointerMove(first, { ...point(first), clientY: 122 });
      expect(list.querySelector('[data-drop-placement="after"]')).toBeTruthy();
      act(() => frame?.(0));
      expect(list.scrollTop).toBeGreaterThan(0);
      update({ sessions: [secondSession] });
      expect(cancel).toHaveBeenCalledWith(1);
      expect(list.hasAttribute("data-dragging")).toBe(false);
      expect(localStorage.getItem("ctmux.desktop.sidebar_order")).toBeNull();
    });

    it.each(["collapsed", "empty"] as const)("moves a %s host above Local without toggling or connecting", (state) => {
      const { local, remote, groups, onSelect, onConnectHost } = sidebar(state);
      const heading = remote.querySelector<HTMLElement>(".host-group-label, .host-group-toggle")!;
      drag(heading, local);
      expect(local.getAttribute("data-drop-placement")).toBe("before");
      drop(heading, local);
      expect(groups()).toEqual([remote, local]);
      expect(heading.getAttribute("aria-expanded")).toBe(state === "collapsed" ? "false" : null);
      expect(onSelect).not.toHaveBeenCalled();
      expect(onConnectHost).not.toHaveBeenCalled();
    });

    it.each(["other host", "outside", "Escape", "lost capture"])("cancels a session drag on %s and keeps the next click", (reason) => {
      const { list, remote, first, second, localRows, onSelect, on_return_to_tab } = sidebar();
      drag(second, first);
      const end = point(reason === "other host" ? remote.querySelector(".session-select")! : first);
      if (reason === "outside") end.clientX = 400;
      if (reason === "Escape") fireEvent.keyDown(second, { key: "Escape" });
      if (reason === "lost capture") fireEvent.lostPointerCapture(second);
      fireEvent.pointerMove(second, end);
      expect(list.querySelector("[data-drop-placement]")).toBeNull();
      fireEvent.pointerUp(second, end);
      fireEvent.click(second, { detail: 1 });
      expect(localRows()).toEqual([first, second]);
      expect(onSelect).not.toHaveBeenCalled();
      expect(on_return_to_tab).not.toHaveBeenCalled();
      fireEvent.pointerDown(second, point(second));
      fireEvent.pointerMove(second, { ...point(second), clientX: 112 });
      drop(second, second);
      expect(onSelect).toHaveBeenCalledExactlyOnceWith(secondSession);
    });

    it("keeps keyboard focus on the moved row and restores both orders after remount", () => {
      const view = sidebar();
      view.second.focus();
      fireEvent.keyDown(view.second, { shiftKey: true, key: "ArrowUp" });
      expect(document.activeElement).toBe(view.second);
      expect(view.localRows()).toEqual([view.second, view.first]);
      const heading = screen.getByRole("button", { name: "Collapse local" });
      act(() => heading.focus());
      fireEvent.keyDown(heading, { shiftKey: true, key: "ArrowDown" });
      expect(document.activeElement).toBe(heading);
      expect(view.groups()).toEqual([view.remote, view.local]);
      expect(screen.getByText("Local moved to position 2 of 2")).toBeTruthy();
      expect(view.onSelect).not.toHaveBeenCalled();
      cleanup();
      const restored = sidebar();
      expect(restored.groups()).toEqual([restored.remote, restored.local]);
      expect(restored.localRows()).toEqual([restored.second, restored.first]);
    });

    it("offers only valid directions in a session's actions menu", () => {
      const { first, second, localRows, onSelect } = sidebar();
      fireEvent.contextMenu(first);
      expect(screen.getByRole("menuitem", { name: "Move up" })).toHaveProperty("disabled", true);
      fireEvent.click(screen.getByRole("menuitem", { name: "Move down" }));
      expect(localRows()).toEqual([second, first]);
      expect(document.activeElement).toBe(first);
      expect(onSelect).not.toHaveBeenCalled();
    });

    it("leaves filtered results in place for pointer and keyboard moves", () => {
      const { first, second, localRows } = sidebar();
      fireEvent.click(screen.getByRole("button", { name: "Search hosts and sessions" }));
      fireEvent.change(screen.getByRole("searchbox"), { target: { value: "local" } });
      drag(second, first);
      drop(second, first);
      expect(localRows()).toEqual([first, second]);
      fireEvent.keyDown(second, { shiftKey: true, key: "ArrowUp" });
      expect(localRows()).toEqual([first, second]);
    });
  });

  describe("Hosts heading", () => {
    it.each([
      ["Add or manage sessions", "menu"],
      ["Search hosts and sessions", "searchbox"],
    ])("dismisses the %s control before Escape returns to the pane", async (name, role) => {
      const user = userEvent.setup();
      const leave = vi.fn();
      const props = renderHostConnection(undefined, { on_return_to_tab: leave });
      const trigger = screen.getByRole("button", { name });
      await user.click(trigger);
      expect(screen.getByRole(role)).toBeTruthy();
      await user.keyboard("{Escape}");
      expect(screen.queryByRole(role)).toBeNull();
      expect(document.activeElement).toBe(trigger);
      expect(leave).not.toHaveBeenCalled();
      await user.keyboard("{Escape}");
      expect(leave).toHaveBeenCalledOnce();
      expect(props.onSelect).not.toHaveBeenCalled();
      expect(props.onNewShell).not.toHaveBeenCalled();
      expect(props.onConnectHost).not.toHaveBeenCalled();
    });

    it("offers New shell directly without selecting a host or opening the menu", async () => {
      const user = userEvent.setup();
      const props = renderHostConnection();
      const heading = within(screen.getByText("Hosts").closest("header")!);
      const create = heading.getByRole("button", { name: "New shell" });
      expect(heading.getAllByRole("button")).toHaveLength(3);
      expect(heading.getByRole("button", { name: "Search hosts and sessions" })).toBeTruthy();
      expect(heading.getByRole("button", { name: "Add or manage sessions" })).toBeTruthy();
      await user.click(create);
      expect(props.onNewShell).toHaveBeenCalledExactlyOnceWith();
      expect(screen.queryByRole("menu")).toBeNull();
      expect(props.onSelect).not.toHaveBeenCalled();
      expect(props.onConnectHost).not.toHaveBeenCalled();
    });

    it("opens the menu by keyboard and dismisses it on selection or Escape", async () => {
      const user = userEvent.setup();
      const props = renderHostConnection();
      const trigger = screen.getByRole("button", { name: "Add or manage sessions" });
      trigger.focus();
      await user.keyboard("{Enter}");
      const menu = within(screen.getByRole("menu", { name: "Add or manage sessions" }));
      expect(document.activeElement).toBe(menu.getByRole("menuitem", { name: "Add existing session" }));
      expect(menu.queryByRole("menuitem", { name: "New shell" })).toBeNull();
      await user.keyboard("{Escape}");
      expect(document.activeElement).toBe(trigger);
      expect(screen.queryByRole("menu")).toBeNull();
      expect(props.onAddExisting).not.toHaveBeenCalled();
      await user.keyboard("{Enter}{Enter}");
      expect(props.onAddExisting).toHaveBeenCalledExactlyOnceWith();
      expect(screen.queryByRole("menu")).toBeNull();
    });

    it.each([
      ["Choose host to connect", "onChooseHost"],
      ["Archived sessions", "on_archives"],
      ["Refresh sessions", "onRefresh"],
    ] as const)("dispatches %s once and closes the heading menu", async (name, callback) => {
      const user = userEvent.setup();
      const props = renderHostConnection(undefined, { onChooseHost: vi.fn(), on_archives: vi.fn() });
      await user.click(openHeadingActions().getByRole("menuitem", { name }));
      expect(props[callback]).toHaveBeenCalledOnce();
      expect(screen.queryByRole("menu")).toBeNull();
      expect(document.activeElement).toBe(screen.getByRole("button", { name: "Add or manage sessions" }));
    });

    it("keeps creation and refresh disabled while busy and omits unavailable commands", async () => {
      const user = userEvent.setup();
      const props = renderHostConnection(undefined, { creating: true, loading: true });
      const create = screen.getByRole("button", { name: "New shell" });
      expect(create).toHaveProperty("disabled", true);
      await user.click(create);
      const actions = openHeadingActions();
      const refresh = actions.getByRole("menuitem", { name: "Refresh sessions" });
      expect(refresh).toHaveProperty("disabled", true);
      expect(actions.queryByRole("menuitem", { name: "Choose host to connect" })).toBeNull();
      expect(actions.queryByRole("menuitem", { name: "Archived sessions" })).toBeNull();
      await user.click(refresh);
      expect(props.onRefresh).not.toHaveBeenCalled();
      expect(props.onNewShell).not.toHaveBeenCalled();
    });
  });

  describe("remembered host disclosure", () => {
    const remote = { ...secondSession, target: remoteHost };
    const sessions = [session, remote];

    it("keeps typing in the same split while folding the active host or another host", async () => {
      const user = userEvent.setup();
      const props = renderHostConnection(undefined, { sessions, selectedSessionKey: sessionKey(session) });
      render(<>
        <div className="terminal-container"><textarea aria-label="First pane" /></div>
        <div className="terminal-container"><textarea aria-label="Second pane" /></div>
        <input aria-label="Other control" />
      </>);
      const input = screen.getByLabelText("Second pane");
      input.focus();
      for (const host of ["local", "Build machine"]) {
        const heading = screen.getByRole("button", { name: "Collapse " + host });
        expect(fireEvent.mouseDown(heading, { button: 2 })).toBe(true);
        await user.click(heading.querySelector(".host-group-name")!);
        expect(heading.getAttribute("aria-expanded")).toBe("false");
        expect(heading.getAttribute("aria-current")).toBe(host === "local" ? "true" : null);
        expect(document.activeElement).toBe(input);
        await user.keyboard("a");
        await user.click(heading);
        expect(heading.getAttribute("aria-expanded")).toBe("true");
        expect(document.activeElement).toBe(input);
        await user.keyboard("b");
      }
      expect(input).toHaveProperty("value", "abab");
      expect(screen.getByLabelText("First pane")).toHaveProperty("value", "");
      screen.getByLabelText("Other control").focus();
      const local = screen.getByRole("button", { name: "Collapse local" });
      await user.click(local);
      expect(document.activeElement).toBe(local);
      await user.keyboard("{ArrowRight}");
      expect(local.getAttribute("aria-expanded")).toBe("true");
      expect(document.activeElement).toBe(local);
      expect(props.onSelect).not.toHaveBeenCalled();
      expect(props.onConnectHost).not.toHaveBeenCalled();
      expect(props.onNewShell).not.toHaveBeenCalled();
    });

    it.each(["{", "null", "{}", '[null, "host:", "ssh:temporary"]'])("ignores invalid saved host keys in %s", (raw) => {
      localStorage.setItem(collapsed_hosts_key, raw);
      renderHostConnection(undefined, { sessions });
      expect(screen.getAllByRole("button", { name: /^Shell —/ })).toHaveLength(2);
      fireEvent.click(screen.getByRole("button", { name: "Collapse local" }));
      expect(JSON.parse(localStorage.getItem(collapsed_hosts_key)!)).toEqual(["local"]);
    });

    it("can still collapse and expand hosts with unavailable storage", () => {
      const unavailable = () => { throw new Error("Unavailable"); };
      vi.stubGlobal("localStorage", { getItem: unavailable, setItem: unavailable, removeItem: unavailable });
      renderHostConnection(undefined, { sessions });
      fireEvent.click(screen.getByRole("button", { name: "Collapse local" }));
      expect(screen.queryByRole("button", { name: "Shell — first" })).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Expand local" }));
      expect(screen.getByRole("button", { name: "Shell — first" })).toBeTruthy();
    });

    it("restores a manual collapse by host ID when the selected session arrives after startup", () => {
      renderHostConnection(undefined, { sessions });
      fireEvent.click(screen.getByRole("button", { name: "Collapse Build machine" }));
      expect(JSON.parse(localStorage.getItem(collapsed_hosts_key)!)).toEqual([targetKey(remoteHost)]);
      cleanup();

      const props = renderHostConnection(undefined, { targets: [session.target], sessions: [], loading: true });
      const renamed = { ...remoteHost, host_name: "Builder", destination: "new-build-host" };
      props.update({
        targets: [session.target, renamed], sessions: [session, { ...remote, target: renamed }],
        selectedSessionKey: sessionKey(remote), loading: false,
      });
      const toggle = screen.getByRole("button", { name: "Expand Builder", expanded: false });
      expect(toggle.getAttribute("aria-current")).toBe("true");
      expect(screen.getByRole("button", { name: "Shell — first" })).toBeTruthy();
      fireEvent.click(toggle);
      cleanup();

      renderHostConnection(undefined, { sessions });
      expect(screen.getByRole("button", { name: "Shell — second" })).toBeTruthy();
    });

    it("remembers both bulk actions across remounts", () => {
      renderHostConnection(undefined, { sessions });
      fireEvent.click(openHeadingActions().getByRole("menuitem", { name: "Collapse all hosts" }));
      cleanup();
      renderHostConnection(undefined, { sessions });
      expect(screen.getByRole("button", { name: "Expand local" })).toBeTruthy();
      expect(screen.getByRole("button", { name: "Expand Build machine" })).toBeTruthy();
      fireEvent.click(openHeadingActions().getByRole("menuitem", { name: "Expand all hosts" }));
      cleanup();
      renderHostConnection(undefined, { sessions });
      expect(screen.getAllByRole("button", { name: /^Shell —/ })).toHaveLength(2);
    });

    it("keeps a revealed host's saved collapse when another host is toggled", () => {
      renderHostConnection(undefined, { sessions, selectedSessionKey: sessionKey(remote) });
      fireEvent.click(screen.getByRole("button", { name: "Collapse Build machine" }));
      fireEvent.click(openHeadingActions().getByRole("menuitem", { name: "Show active session" }));
      expect(document.activeElement).toBe(screen.getByRole("button", { name: "Shell — second" }));
      fireEvent.click(screen.getByRole("button", { name: "Collapse local" }));
      cleanup();
      renderHostConnection(undefined, { sessions });
      expect(screen.getByRole("button", { name: "Expand local" })).toBeTruthy();
      expect(screen.getByRole("button", { name: "Expand Build machine" })).toBeTruthy();
    });

    it("keeps an SSH destination without a stable host ID in memory only", () => {
      const target: ConnectionTarget = { kind: "ssh", destination: "temporary" };
      const props = { targets: [session.target, target], sessions: [session, { ...secondSession, target }] };
      renderHostConnection(undefined, props);
      fireEvent.click(screen.getByRole("button", { name: "Collapse temporary" }));
      expect(screen.getByRole("button", { name: "Expand temporary" })).toBeTruthy();
      fireEvent.click(screen.getByRole("button", { name: "Collapse local" }));
      expect(JSON.parse(localStorage.getItem(collapsed_hosts_key)!)).toEqual(["local"]);
      cleanup();
      renderHostConnection(undefined, props);
      expect(screen.getByRole("button", { name: "Collapse temporary" })).toBeTruthy();
      expect(screen.getByRole("button", { name: "Expand local" })).toBeTruthy();
    });
  });

  describe("bulk host disclosure", () => {
    const collapse = "Collapse all hosts";
    const expand = "Expand all hosts";

    it("keeps tasks and empty hosts available and can reveal just the active session after collapsing", async () => {
      const user = userEvent.setup();
      const remote = { ...secondSession, target: remoteHost };
      const empty: ConnectionTarget = { kind: "ssh", host_id: "idle", host_name: "Idle", destination: "idle" };
      const props = renderHostConnection(undefined, {
        targets: [session.target, remoteHost, empty], sessions: [session, remote], selectedSessionKey: sessionKey(remote),
        interactiveTasks: [interactiveTask()], onSelectTask: vi.fn(),
      });
      const trigger = screen.getByRole("button", { name: "Add or manage sessions" });
      const menu = openHeadingActions();
      expect(menu.queryByRole("menuitem", { name: expand })).toBeNull();
      menu.getByRole("menuitem", { name: collapse }).focus();
      await user.keyboard("{Enter}");
      expect(document.activeElement).toBe(trigger);
      expect(screen.queryByRole("button", { name: /^Shell —/ })).toBeNull();
      expect(screen.getByRole("button", { name: "Dev server — interactive task" })).toBeTruthy();
      expect(screen.getByRole("region", { name: "Idle sessions" }).querySelector(".host-group-toggle")).toBeNull();
      expect(screen.getByRole("button", { name: "Expand Build machine" }).getAttribute("aria-current")).toBe("true");

      const closed = openHeadingActions();
      expect(closed.queryByRole("menuitem", { name: collapse })).toBeNull();
      expect(closed.getByRole("menuitem", { name: expand })).toBeTruthy();
      await user.click(closed.getByRole("menuitem", { name: "Show active session" }));
      expect(document.activeElement).toBe(screen.getByRole("button", { name: "Shell — second" }));
      expect(screen.getByRole("button", { name: "Expand local" })).toBeTruthy();
      const mixed = openHeadingActions();
      expect(mixed.getByRole("menuitem", { name: collapse })).toBeTruthy();
      await user.click(mixed.getByRole("menuitem", { name: expand }));
      expect(document.activeElement).toBe(trigger);
      expect(screen.getAllByRole("button", { name: /^Shell —/ })).toHaveLength(2);
      expect(props.onConnectHost).not.toHaveBeenCalled();
      expect(props.onSelect).not.toHaveBeenCalled();
      expect(props.onSelectTask).not.toHaveBeenCalled();
    });

    it("counts hosts with sessions, excluding empty hosts and interactive tasks", () => {
      renderHostConnection(undefined, { sessions: [session, secondSession], interactiveTasks: [interactiveTask()] });
      expect(openHeadingActions().queryByRole("menuitem", { name: /^(Collapse|Expand) all hosts$/ })).toBeNull();
    });

    it("limits both actions to matching groups without changing the unfiltered disclosures", async () => {
      renderHostConnection(undefined, { sessions: [session, { ...session, target: remoteHost }] });
      fireEvent.click(screen.getByRole("button", { name: "Collapse local" }));
      const { user, filter } = await openFilter();
      await user.type(filter, "first");
      await user.click(openHeadingActions().getByRole("menuitem", { name: collapse }));
      expect(screen.queryByRole("button", { name: "Shell — first" })).toBeNull();
      await user.click(openHeadingActions().getByRole("menuitem", { name: expand }));
      expect(screen.getAllByRole("button", { name: "Shell — first" })).toHaveLength(2);
      expect(JSON.parse(localStorage.getItem(collapsed_hosts_key)!)).toEqual(["local"]);
      await user.clear(filter);
      expect(screen.getByRole("button", { name: "Expand local" })).toBeTruthy();
      expect(screen.getByRole("button", { name: "Collapse Build machine" })).toBeTruthy();
      await user.type(filter, "local");
      expect(openHeadingActions().queryByRole("menuitem", { name: /^(Collapse|Expand) all hosts$/ })).toBeNull();
    });
  });

  describe("compact session rows", () => {
    const preference = "ctmux.desktop.compact_sessions";
    const toggle = () => openHeadingActions().getByRole("menuitemcheckbox", { name: "Compact session rows" });
    afterEach(() => localStorage.removeItem(preference));

    it("includes the density checkbox in keyboard navigation and returns focus after toggling", async () => {
      const user = userEvent.setup();
      renderHostConnection();
      const trigger = screen.getByRole("button", { name: "Add or manage sessions" });
      await user.click(trigger);
      await user.keyboard("{End}");
      expect(document.activeElement).toBe(toggle());
      await user.keyboard(" ");
      expect(screen.queryByRole("menu")).toBeNull();
      expect(document.activeElement).toBe(trigger);
      expect(toggle().getAttribute("aria-checked")).toBe("true");
    });

    it("keeps a compact task's state, markers and keyboard actions when switching density", async () => {
      const key = "task:local:task-1";
      const props = renderHostConnection(undefined, {
        interactiveTasks: [interactiveTask()], openTabKeys: new Set([key]), pinned_tab_keys: new Set([key]),
        unseen_output_keys: new Set([key]), onSelectTask: vi.fn(), onCloseTaskTab: vi.fn(),
      });
      const row = screen.getByRole("button", { name: "Dev server — interactive task" });
      const details = () => row.querySelector("small")?.textContent;
      expect(details()).toBe("Interactive · running");
      expect(row.querySelector('.task-state-icon.running[aria-hidden="true"]')).toBeTruthy();
      fireEvent.click(toggle());
      expect(row.closest("[data-compact]")).toBeTruthy();
      expect(details()).toBe("running");
      expect(row.querySelector(".session-pin")).toBeTruthy();
      expect(row.querySelector(".session-unseen")).toBeTruthy();
      expect(row.title).toContain("running");
      expect(row.getAttribute("aria-description")).toContain("running");

      const user = userEvent.setup();
      row.focus();
      await user.keyboard("{Shift>}{F10}{/Shift}");
      expect(document.activeElement).toBe(screen.getByRole("menuitem", { name: "Close tab" }));
      await user.keyboard("{Escape}/Dev");
      expect(row.closest("[data-compact]")).toBeNull();
      expect(details()).toBe("Interactive · running");
      await user.keyboard("{Escape}{Escape}");
      expect(document.activeElement).toBe(row);
      expect(row.closest("[data-compact]")).toBeTruthy();
      props.update({ closingTabKeys: new Set([key]) });
      expect(row.closest("[data-compact]")).toBeNull();
      expect(details()).toBe("Closing tab…");
      expect(row.getAttribute("aria-description")).toContain("running");
      expect(props.onSelectTask).not.toHaveBeenCalled();
      expect(props.onCloseTaskTab).not.toHaveBeenCalled();
    });

    it("updates the compact task icon and text together when a run fails", () => {
      localStorage.setItem(preference, "true");
      const task = interactiveTask();
      const props = renderHostConnection(undefined, { interactiveTasks: [task] });
      const row = screen.getByRole("button", { name: "Dev server — interactive task" });
      props.update({ interactiveTasks: [{ ...task, active_run: { ...task.active_run!, state: "failed" } }] });
      expect(row.querySelector(".task-state-icon.failed svg")).toBeTruthy();
      expect(row.querySelector("small")?.textContent).toBe("failed");
      expect(row.getAttribute("aria-description")).toContain("failed");
      expect(row.title).toContain("failed");
      expect(row.title).not.toContain("running");
    });

    it("keeps the distinct part of each session name visible within its host at both densities", () => {
      renderHostConnection(undefined, {
        sessions: [
          { ...session, name: "Build 0" },
          { ...secondSession, name: "Build 1" },
          { ...session, name: "Build 7", target: remoteHost },
        ],
      });
      for (const compact of [false, true]) {
        if (compact) fireEvent.click(toggle());
        for (const suffix of ["0", "1", "7"]) {
          const name = `Build ${suffix}`;
          const row = screen.getByRole("button", { name: `Shell — ${name}` });
          expect(!!row.closest("[data-compact]")).toBe(compact);
          expect(row.querySelector("strong")?.textContent).toBe(name);
          expect(row.querySelector("strong .distinct-label > bdi")?.textContent?.trim())
            .toBe(suffix === "7" ? undefined : suffix);
          expect(row.title).toBe(`${name}\nShell`);
        }
      }
    });

    it("distinguishes matching folder names and restores full search results without changing preference", async () => {
      const saved: SessionSummary = { ...secondSession, status: "unknown" };
      const props = renderHostConnection(undefined, {
        sessions: [session, saved],
        shellStates: new Map([
          [sessionKey(session), { ...shellState, cwd_display: "~/project/web/src" }],
          [sessionKey(saved), { ...shellState, cwd_display: "~/project/api/src" }],
        ]),
        attachmentStates: new Map([[sessionKey(session), { ...initialAttachmentState(), phase: "attached" }]]),
        unseen_output_keys: new Set([sessionKey(saved)]),
        openTabKeys: new Set([sessionKey(session), sessionKey(saved)]),
        pinned_tab_keys: new Set([sessionKey(saved)]),
        selectedSessionKey: sessionKey(session),
      });
      const folders = () => Array.from(document.querySelectorAll(".session-directory"), (node) => node.textContent);
      expect(toggle().getAttribute("aria-checked")).toBe("false");
      expect(folders()).toEqual(["~/project/web/src", "~/project/api/src"]);
      fireEvent.click(toggle());
      expect(folders()).toEqual(["web/src", "api/src"]);
      expect(document.querySelector('.session-row[data-compact="attached"] [aria-current="true"]')).toBeTruthy();
      const saved_row = document.querySelector('.session-row[data-compact="observed"][data-unseen-output]')!;
      expect(saved_row.querySelector(".session-pin")).toBeTruthy();
      expect(saved_row.querySelector(".session-unseen")).toBeTruthy();
      expect(saved_row.querySelector("small")?.title).toContain("~/project/api/src");
      expect(saved_row.querySelector("small")?.title).toContain("Pinned tab");
      expect(saved_row.querySelector(".session-select")?.getAttribute("aria-description")).toContain("Saved");
      const { user, filter } = await openFilter();
      await user.type(filter, "project");
      expect(toggle()).toHaveProperty("disabled", true);
      expect(toggle().title).toBe("Search results always show session details");
      expect(document.querySelector(".session-row[data-compact]")).toBeNull();
      expect(document.querySelectorAll(".session-directory mark")).toHaveLength(2);
      await user.keyboard("{Escape}");
      expect(screen.getByRole("searchbox")).toBe(filter);
      await user.click(filter);
      await user.keyboard("{Escape}");
      expect(folders()).toEqual(["web/src", "api/src"]);
      expect(props.onSelect).not.toHaveBeenCalled();
      expect(props.onConnectHost).not.toHaveBeenCalled();
      cleanup();
      renderHostConnection();
      expect(toggle().getAttribute("aria-checked")).toBe("true");
      fireEvent.click(toggle());
      expect(localStorage.getItem(preference)).toBeNull();
    });

    it("retains failure, connection progress, and missing session details", () => {
      renderHostConnection(undefined, {
        sessions: [session, secondSession, { ...listedOnlySession, status: "missing" }],
        attachmentStates: new Map([
          [sessionKey(session), { ...initialAttachmentState(), phase: "error" }],
          [sessionKey(secondSession), { ...initialAttachmentState(), phase: "reconnecting" }],
        ]),
      });
      fireEvent.click(toggle());
      expect(document.querySelector(".session-row[data-compact]")).toBeNull();
      expect(Array.from(document.querySelectorAll<HTMLElement>(".session-status"), (node) => node.dataset.status))
        .toEqual(["error", "reconnecting", "missing"]);
    });

    it("keeps the visible row at the same offset when the selection is above the viewport", () => {
      renderHostConnection(undefined, { sessions: [session, secondSession], selectedSessionKey: sessionKey(session) });
      const { list, place } = listGeometry();
      const [first, second] = list.querySelectorAll<HTMLElement>(".session-row");
      place(first, 10);
      list.scrollTop = 140;
      second.getBoundingClientRect = () => {
        const compact = second.hasAttribute("data-compact");
        return new DOMRect(10, 24 + (compact ? 112 : 192) - list.scrollTop, 220, compact ? 30 : 46);
      };
      fireEvent.click(toggle());
      expect(list.scrollTop).toBe(60);
      fireEvent.click(toggle());
      expect(list.scrollTop).toBe(140);
    });

    it("anchors a visible host heading when all session rows are above the viewport", () => {
      renderHostConnection(undefined, { sessions: [session], selectedSessionKey: sessionKey(session) });
      const { list, place } = listGeometry();
      const first = list.querySelector(".session-row")!;
      place(first, 10);
      list.scrollTop = 140;
      const host = screen.getByRole("region", { name: "Build machine sessions" });
      host.querySelector(".host-group-header")!.getBoundingClientRect = () => {
        const top = first.hasAttribute("data-compact") ? 176 : 192;
        return new DOMRect(10, 24 + top - list.scrollTop, 220, 32);
      };
      fireEvent.click(toggle());
      expect(list.scrollTop).toBe(124);
      fireEvent.click(toggle());
      expect(list.scrollTop).toBe(140);
    });

    it("allows compact rows when local storage is unavailable", () => {
      vi.stubGlobal("localStorage", {
        getItem: () => { throw new Error("Unavailable"); },
        setItem: () => { throw new Error("Unavailable"); },
        removeItem: vi.fn(),
      });
      renderHostConnection();
      fireEvent.click(toggle());
      expect(toggle().getAttribute("aria-checked")).toBe("true");
      expect(document.querySelector(".session-row[data-compact]")).toBeTruthy();
    });
  });

  it("reveals a newly selected shell or task without changing focus or undoing manual scrolling", () => {
    const onSelectTask = vi.fn();
    const props = renderHostConnection(undefined, {
      sessions: [session, secondSession],
      interactiveTasks: [interactiveTask()],
      onSelectTask,
    });
    const { list, place } = listGeometry();
    const task = screen.getByRole("button", { name: "Dev server — interactive task" });
    place(task.closest(".session-row")!, 8);
    place(screen.getByRole("button", { name: "Shell — first" }).closest(".session-row")!, 82);
    place(screen.getByRole("button", { name: "Shell — second" }).closest(".session-row")!, 208);
    const trigger = screen.getByRole("button", { name: "Search hosts and sessions" });
    trigger.focus();

    const key = sessionKey(secondSession);
    props.update({ selectedSessionKey: key });
    expect(list.scrollTop).toBe(128);
    expect(document.activeElement).toBe(trigger);

    list.scrollTop = 72;
    fireEvent.scroll(list);
    props.update({ selectedSessionKey: key, shellStates: new Map([[key, shellState]]) });
    expect(list.scrollTop).toBe(72);
    props.update({ selectedSessionKey: sessionKey(session) });
    expect(list.scrollTop).toBe(72);

    props.update({ selectedSessionKey: "task:local:task-1" });
    expect(list.scrollTop).toBe(8);
    expect(task.getAttribute("aria-current")).toBe("true");
    expect(document.activeElement).toBe(trigger);
    expect(props.onSelect).not.toHaveBeenCalled();
    expect(onSelectTask).not.toHaveBeenCalled();
  });

  it.each([
    { height: 120, expected: 112 },
    { height: 77, expected: 150 },
  ])("reserves space for the sticky heading only when it fits with the selected row at $height px", ({ height, expected }) => {
    const props = renderHostConnection(undefined, { sessions: [session] });
    const { list, place, pinHostHeader } = listGeometry(height);
    pinHostHeader(screen.getByRole("region", { name: "local sessions" }), 38);
    place(screen.getByRole("button", { name: "Shell — first" }).closest(".session-row")!, 150);
    list.scrollTop = 200;

    props.update({ selectedSessionKey: sessionKey(session) });
    expect(list.scrollTop).toBe(expected);
  });

  it("reveals the collapsed host and names its selected session without expanding or connecting", () => {
    const remote = { ...secondSession, target: remoteHost, name: "Release logs" };
    const props = renderHostConnection(undefined, {
      sessions: [session, { ...listedOnlySession, target: remoteHost }, remote],
    });
    fireEvent.click(screen.getByRole("button", { name: "Collapse Build machine" }));
    const toggle = screen.getByRole("button", { name: "Expand Build machine" });
    const { list, place } = listGeometry();
    place(toggle.closest(".host-group-header")!, 190, 30);
    place(screen.getByRole("button", { name: "Shell — first" }).closest(".session-row")!, 50);

    props.update({ selectedSessionKey: sessionKey(remote) });
    expect(list.scrollTop).toBe(100);
    expect(toggle.getAttribute("aria-current")).toBe("true");
    expect(toggle.getAttribute("aria-description")).toContain(remote.name);
    expect(toggle.querySelector(".host-group-current")?.textContent).toBe(remote.name);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByRole("button", { name: "Shell — Release logs" })).toBeNull();

    props.update({ selectedSessionKey: sessionKey(session) });
    expect(toggle.hasAttribute("aria-current")).toBe(false);
    expect(toggle.getAttribute("aria-description")).not.toContain(remote.name);
    expect(toggle.querySelector(".host-group-current")).toBeNull();
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(props.onConnectHost).not.toHaveBeenCalled();
    expect(props.onSelect).not.toHaveBeenCalled();
  });

  describe("host disclosure while scrolling", () => {
    function stickyHost(toggle: HTMLElement, top: number) {
      const { list, place } = listGeometry();
      const group = toggle.closest(".host-group")!;
      const heading = toggle.closest(".host-group-header")!;
      place(group, top, 640);
      // A collapsed group no longer has rows to hold its sticky heading up.
      heading.getBoundingClientRect = () => {
        const natural = group.getBoundingClientRect().top;
        const expanded = toggle.getAttribute("aria-expanded") === "true";
        return new DOMRect(10, expanded ? Math.max(natural, list.getBoundingClientRect().top) : natural, 220, 32);
      };
      toggle.getBoundingClientRect = heading.getBoundingClientRect;
      return { list, place };
    }

    it("keeps a sticky heading visible after a click collapses a host with the selection elsewhere", () => {
      const active = { ...secondSession, target: remoteHost };
      const props = renderHostConnection(undefined, {
        sessions: [session, active], selectedSessionKey: sessionKey(active),
      });
      const toggle = screen.getByRole("button", { name: "Collapse local" });
      const { list, place } = stickyHost(toggle, 0);
      const selected = screen.getByRole("button", { name: "Shell — second" });
      place(selected.closest(".session-row")!, 820);
      list.scrollTop = 280;
      fireEvent.scroll(list);
      expect(toggle.getBoundingClientRect().top).toBe(list.getBoundingClientRect().top);

      fireEvent.click(toggle);

      expect(toggle.getAttribute("aria-expanded")).toBe("false");
      expect(document.activeElement).toBe(toggle);
      expect(list.scrollTop).toBe(0);
      expect(toggle.getBoundingClientRect().top).toBe(list.getBoundingClientRect().top);
      expect(selected.getAttribute("aria-current")).toBe("true");
      expect(props.onSelect).not.toHaveBeenCalled();
      expect(props.onConnectHost).not.toHaveBeenCalled();
    });

    it("keeps keyboard focus and scroll on the heading when expanding a host with a distant selection", async () => {
      const user = userEvent.setup();
      const active = { ...secondSession, target: remoteHost };
      const props = renderHostConnection(undefined, {
        sessions: [session, active], selectedSessionKey: sessionKey(active),
      });
      const selected = screen.getByRole("button", { name: "Shell — second" });
      const toggle = screen.getByRole("button", { name: "Collapse Build machine" });
      fireEvent.click(toggle);
      const { list, place } = stickyHost(toggle, 96);
      place(selected.closest(".session-row")!, 580);
      list.scrollTop = 64;
      const top = toggle.getBoundingClientRect().top;
      expect(document.activeElement).toBe(toggle);

      await user.keyboard("{ArrowRight}");

      expect(toggle.getAttribute("aria-expanded")).toBe("true");
      expect(document.activeElement).toBe(toggle);
      expect(list.scrollTop).toBe(64);
      expect(toggle.getBoundingClientRect().top).toBe(top);
      expect(selected.getAttribute("aria-current")).toBe("true");
      expect(props.onSelect).not.toHaveBeenCalled();
      expect(props.onConnectHost).not.toHaveBeenCalled();
    });
  });

  describe("show active session", () => {
    const locate = (name = "Show active session") => openHeadingActions().getByRole("menuitem", { name });

    it("points back to the selected session when its name has scrolled behind the sticky heading", () => {
      const props = renderHostConnection(undefined, { sessions: [session], selectedSessionKey: sessionKey(session) });
      const { list, place, pinHostHeader } = listGeometry();
      const row = screen.getByRole("button", { name: "Shell — first" });
      place(row.closest(".session-row")!, 70);
      pinHostHeader(row.closest(".session-group")!, 30);
      list.scrollTop = 80;
      fireEvent.scroll(list);
      const button = screen.getByRole("button", { name: "Show active session above · first" });
      expect(button.getAttribute("aria-controls")).toBe(list.id);
      expect(button.textContent).toBe("first");
      expect(list.scrollTop).toBe(80);
      fireEvent.click(button);
      expect(list.scrollTop).toBe(40);
      expect(document.activeElement).toBe(row);
      expect(button.isConnected).toBe(false);
      expect(props.onSelect).not.toHaveBeenCalled();
    });

    it("can return by keyboard to an interactive task below the viewport without opening it", async () => {
      const user = userEvent.setup();
      const onSelectTask = vi.fn();
      renderHostConnection(undefined, { interactiveTasks: [interactiveTask()], selectedSessionKey: "task:local:task-1", onSelectTask });
      const { list, place } = listGeometry();
      const task = screen.getByRole("button", { name: "Dev server — interactive task" });
      place(task.closest(".session-row")!, 215);
      fireEvent.scroll(list);
      const jump = screen.getByRole("button", { name: "Show active session below · Dev server" });
      act(() => jump.focus());
      await user.keyboard("{Enter}");
      expect(document.activeElement).toBe(task);
      expect(list.scrollTop).toBe(135);
      expect(onSelectTask).not.toHaveBeenCalled();
    });

    it("keeps the shortcut focused while scrolling back and restores the heading when leaving it", () => {
      renderHostConnection(undefined, { sessions: [session], selectedSessionKey: sessionKey(session) });
      const { list, place } = listGeometry();
      place(screen.getByRole("button", { name: "Shell — first" }).closest(".session-row")!, 40);
      list.scrollTop = 100;
      fireEvent.scroll(list);
      const jump = screen.getByRole("button", { name: "Show active session above · first" });
      act(() => jump.focus());
      list.scrollTop = 0;
      fireEvent.scroll(list);
      expect(document.activeElement).toBe(jump);
      act(() => screen.getByRole("button", { name: "Search hosts and sessions" }).focus());
      expect(jump.isConnected).toBe(false);
      expect(screen.getByText("Hosts")).toBeTruthy();
    });

    it("reveals an offscreen collapsed remote without connecting or expanding another host", () => {
      const remote = { ...session, target: remoteHost, name: "Release" };
      const props = renderHostConnection(undefined, {
        sessions: [session, remote], selectedSessionKey: sessionKey(remote),
      });
      fireEvent.click(screen.getByRole("button", { name: "Collapse local" }));
      fireEvent.click(screen.getByRole("button", { name: "Collapse Build machine" }));
      const { list, place } = listGeometry();
      const host = screen.getByRole("button", { name: "Expand Build machine" });
      place(host.closest(".host-group-header")!, 160, 30);
      fireEvent.scroll(list);
      fireEvent.click(screen.getByRole("button", { name: "Show active session below · Release" }));
      expect(document.activeElement).toBe(screen.getByRole("button", { name: "Shell — Release" }));
      expect(screen.getByRole("button", { name: "Expand local" })).toBeTruthy();
      expect(props.onSelect).not.toHaveBeenCalled();
      expect(props.onConnectHost).not.toHaveBeenCalled();
    });

    it("does not show a shortcut to a closing tab or a partially visible row", () => {
      const key = sessionKey(session);
      const props = renderHostConnection(undefined, { sessions: [session], selectedSessionKey: key });
      const { list, place } = listGeometry();
      const row = screen.getByRole("button", { name: "Shell — first" });
      place(row.closest(".session-row")!, 98);
      fireEvent.scroll(list);
      expect(screen.queryByRole("button", { name: /Show active session/ })).toBeNull();
      list.scrollTop = 180;
      fireEvent.scroll(list);
      expect(screen.getByRole("button", { name: /Show active session above/ })).toBeTruthy();
      props.update({ closingTabKeys: new Set([key]) });
      expect(screen.queryByRole("button", { name: /Show active session/ })).toBeNull();
    });

    it("returns from manual scrolling below the sticky heading only on request", () => {
      const props = renderHostConnection(undefined, {
        sessions: [session, secondSession], selectedSessionKey: sessionKey(session),
      });
      const { list, place, pinHostHeader } = listGeometry();
      const row = screen.getByRole("button", { name: "Shell — first" });
      place(row.closest(".session-row")!, 70);
      pinHostHeader(row.closest(".session-group")!, 30);
      for (const top of [150, 280]) {
        list.scrollTop = top;
        props.update({ shellStates: new Map([[sessionKey(session), shellState]]) });
        expect(list.scrollTop).toBe(top);
        fireEvent.click(locate());
        expect(list.scrollTop).toBe(40);
        expect(document.activeElement).toBe(row);
      }
      expect(props.onSelect).not.toHaveBeenCalled();
    });

    it("clears a hiding filter and expands only the active host even with duplicate session IDs", async () => {
      const remote = { ...session, target: remoteHost, name: "Release logs" };
      const props = renderHostConnection(undefined, {
        sessions: [session, remote], selectedSessionKey: sessionKey(remote),
      });
      fireEvent.click(screen.getByRole("button", { name: "Collapse Build machine" }));
      fireEvent.click(screen.getByRole("button", { name: "Collapse local" }));
      const { user, filter } = await openFilter();
      await user.type(filter, "local");
      const reveal = locate("Clear filter and show active session");
      reveal.focus();
      await user.keyboard("{Enter}");
      expect(screen.queryByRole("searchbox")).toBeNull();
      expect(document.activeElement).toBe(screen.getByRole("button", { name: "Shell — Release logs" }));
      expect(screen.getByRole("button", { name: "Expand local", expanded: false })).toBeTruthy();
      expect(props.onSelect).not.toHaveBeenCalled();
      expect(props.onConnectHost).not.toHaveBeenCalled();
    });

    it("preserves a matching search and its independent disclosure state", async () => {
      const remote = { ...session, target: remoteHost };
      renderHostConnection(undefined, { sessions: [remote], selectedSessionKey: sessionKey(remote) });
      const collapse = () => screen.getByRole("button", { name: "Collapse Build machine" });
      fireEvent.click(collapse());
      const { user, filter } = await openFilter();
      await user.type(filter, "first");
      await user.click(collapse());
      await user.click(locate());
      expect(document.activeElement).toBe(screen.getByRole("button", { name: "Shell — first" }));
      expect(screen.getByRole("searchbox")).toHaveProperty("value", "first");
      await user.keyboard("{Escape}");
      expect(screen.getByRole("button", { name: "Expand Build machine", expanded: false })).toBeTruthy();
    });

    it("locates an interactive task without opening its underlying shell", async () => {
      const props = renderHostConnection(undefined, {
        interactiveTasks: [interactiveTask()], selectedSessionKey: "task:local:task-1", onSelectTask: vi.fn(),
      });
      const { user, filter } = await openFilter();
      await user.type(filter, "first");
      await user.click(locate("Clear filter and show active session"));
      expect(document.activeElement).toBe(screen.getByRole("button", { name: "Dev server — interactive task" }));
      expect(props.onSelectTask).not.toHaveBeenCalled();
      expect(props.onSelect).not.toHaveBeenCalled();
    });

    it("disables the action without an available session row", () => {
      const props = renderHostConnection(undefined, { sessions: [session] });
      expect(locate()).toHaveProperty("disabled", true);
      props.update({ selectedSessionKey: sessionKey(secondSession) });
      expect(locate()).toHaveProperty("disabled", true);
      props.update({ selectedSessionKey: sessionKey(session), closingSessionKeys: new Set([sessionKey(session)]) });
      expect(locate()).toHaveProperty("disabled", true);
      props.update({ closingSessionKeys: new Set(), closingTabKeys: new Set([sessionKey(session)]) });
      expect(locate()).toHaveProperty("disabled", true);
    });
  });

  it("keeps a previously visible session in view after a resize or a host header reflow", () => {
    const resized = mockListResizeObserver();
    const props = renderHostConnection(undefined, { sessions: [session] });
    const { list, place, resize } = listGeometry(220);
    const row = screen.getByRole("button", { name: "Shell — first" }).closest(".session-row")!;
    place(row, 160);
    props.update({ selectedSessionKey: sessionKey(session) });
    resized();
    expect(list.scrollTop).toBe(0);
    resize(120);
    resized();
    expect(list.scrollTop).toBe(80);
    place(row, 188);
    resized();
    expect(list.scrollTop).toBe(108);
    list.scrollTop = 0;
    fireEvent.scroll(list);
    resize(110);
    resized();
    expect(list.scrollTop).toBe(0);
    expect(props.onSelect).not.toHaveBeenCalled();
  });

  it("keeps the focused row visible ahead of the selected row when the list shrinks", () => {
    const resized = mockListResizeObserver();
    const props = renderHostConnection(undefined, { sessions: [session, secondSession] });
    const { list, place, resize } = listGeometry(240);
    const current = screen.getByRole("button", { name: "Shell — first" });
    const focused = screen.getByRole("button", { name: "Shell — second" });
    place(current.closest(".session-row")!, 35);
    place(focused.closest(".session-row")!, 180);
    props.update({ selectedSessionKey: sessionKey(session) });
    resized();
    act(() => focused.focus());
    resize(100);
    resized();
    expect(list.scrollTop).toBe(120);
    expect(document.activeElement).toBe(focused);
    expect(screen.getByRole("button", { name: "Show active session above · first" })).toBeTruthy();
    expect(props.onSelect).not.toHaveBeenCalled();
  });

  it("reveals a pending selection once the hidden sidebar has a height", () => {
    const resized = mockListResizeObserver();
    const props = renderHostConnection(undefined, { sessions: [session] });
    const { list, place, resize } = listGeometry(0);
    place(screen.getByRole("button", { name: "Shell — first" }).closest(".session-row")!, 208);
    props.update({ selectedSessionKey: sessionKey(session) });
    expect(list.scrollTop).toBe(0);

    resize(120);
    resized();
    expect(list.scrollTop).toBe(128);

    list.scrollTop = 16;
    fireEvent.scroll(list);
    resize(140);
    resized();
    expect(list.scrollTop).toBe(16);
  });

  async function openFilter() {
    const user = userEvent.setup();
    const trigger = screen.getByRole("button", { name: "Search hosts and sessions" });
    await user.click(trigger);
    const filter = screen.getByRole<HTMLInputElement>("searchbox", { name: "Filter hosts and sessions" });
    expect(document.activeElement).toBe(filter);
    return { user, trigger, filter };
  }

  it("scopes activity to each open shell or task and keeps unread markers separate", () => {
    const store = new TabActivityStore();
    const pane = Symbol();
    const remote = { ...session, target: remoteHost, name: "Compile" };
    const key = sessionKey(session);
    const other = sessionKey(remote);
    const task_key = "task:local:task-1";
    store.update(key, pane, { extension_id: "htop", name: "htop", kind: "metric", metric: "CPU", samples: [12.5, 40] });
    store.update(other, pane, { extension_id: "cargo", name: "Cargo", kind: "progress", percent: 75 });
    store.update(task_key, pane, { extension_id: "codex", name: "Codex", kind: "running" });
    const view = renderHostConnection(undefined, {
      sessions: [session, remote], interactiveTasks: [interactiveTask()],
      openTabKeys: new Set([key, other, task_key]), pinned_tab_keys: new Set([other]),
    }, store);
    const local = screen.getByRole("button", { name: "Shell — first" });
    const build = screen.getByRole("button", { name: "Shell — Compile" });
    const task = screen.getByRole("button", { name: "Dev server — interactive task" });
    expect(local.querySelector('[data-tab-activity="metric"] polyline')).toBeTruthy();
    expect(local.getAttribute("aria-description")).toContain("htop CPU 40%");
    expect(build.querySelector('.session-tab-markers [data-tab-activity="progress"]')?.getAttribute("data-percent")).toBe("75");
    expect(build.querySelector(".session-pin")).toBeTruthy();
    expect(build.title).toContain("Cargo progress 75%");
    expect(task.querySelector(".task-state-icon")).toBeTruthy();
    expect(task.getAttribute("aria-description")).toContain("Codex working");
    expect(document.querySelector(".session-unseen")).toBeNull();
    act(() => store.update(task_key, pane, null));
    view.update({ unseen_output_keys: new Set([task_key]) });
    expect(task.querySelector(".tab-progress")).toBeNull();
    expect(task.querySelector(".session-unseen")).toBeTruthy();
    expect(task.title).not.toContain("Codex working");
  });

  it("keeps Codex prompts visible on selected shell and task rows without duplicating unread dots", () => {
    const store = new TabActivityStore();
    const key = sessionKey(session);
    const task_key = "task:local:task-1";
    const prompt = { extension_id: "codex", name: "Codex", kind: "attention" } as const;
    store.update(key, Symbol(), { ...prompt, reason: "question" });
    store.update(task_key, Symbol(), { ...prompt, reason: "approval" });
    const view = renderHostConnection(undefined, {
      sessions: [session], interactiveTasks: [interactiveTask()], selectedSessionKey: key,
      openTabKeys: new Set([key, task_key]), pinned_tab_keys: new Set([key]),
    }, store);
    const shell = screen.getByRole("button", { name: "Shell — first", current: true });
    expect(shell.querySelector('.session-tab-markers [data-reason="question"]')).toBeTruthy();
    expect(shell.querySelector(".session-pin")).toBeTruthy();
    expect(shell.title).toContain("Codex has a question");
    expect(shell.getAttribute("aria-description")).toContain("Codex has a question");
    view.update({ selectedSessionKey: task_key, unseen_output_keys: new Set([key]) });
    const task = screen.getByRole("button", { name: "Dev server — interactive task", current: true });
    expect(task.querySelector('.session-tab-markers [data-reason="approval"]')).toBeTruthy();
    expect(task.getAttribute("aria-description")).toContain("Codex needs approval");
    expect(task.title).toContain("Codex needs approval");
    expect(shell.getAttribute("aria-description")).toContain("Codex has a question · Unseen output");
    expect(shell.querySelectorAll(".tab-attention circle")).toHaveLength(1);
    expect(document.querySelector(".session-unseen")).toBeNull();
  });

  it("scopes unseen output to the matching host and task and counts only filtered shells", async () => {
    const remote = { ...session, target: remoteHost, name: "Compile" };
    const other = { ...secondSession, target: remoteHost, name: "Release" };
    const props = renderHostConnection(undefined, {
      sessions: [session, remote, other],
      interactiveTasks: [interactiveTask()],
      openTabKeys: new Set([sessionKey(session), sessionKey(remote), sessionKey(other)]),
      unseen_output_keys: new Set([sessionKey(remote), "task:local:task-1"]),
    });
    const local = screen.getByRole("button", { name: "Shell — first" });
    expect(local.closest(".session-row")?.hasAttribute("data-unseen-output")).toBe(false);
    expect(local.getAttribute("aria-description")).not.toContain("Unseen output");
    for (const name of ["Shell — Compile", "Dev server — interactive task"]) {
      const select = screen.getByRole("button", { name });
      expect(select.closest(".session-row")?.getAttribute("data-unseen-output")).toBe("true");
      expect(select.getAttribute("aria-description")).toContain("Unseen output");
    }

    fireEvent.click(screen.getByRole("button", { name: "Collapse local" }));
    expect(screen.getByRole("button", { name: "Expand local" }).querySelector(".host-group-unseen")).toBeNull();
    const { user, filter } = await openFilter();
    await user.type(filter, "Release");
    fireEvent.click(screen.getByRole("button", { name: "Collapse Build machine" }));
    const toggle = screen.getByRole("button", { name: "Expand Build machine" });
    expect(toggle.querySelector(".host-group-count")?.textContent).toBe("1");
    expect(toggle.querySelector(".host-group-unseen")).toBeNull();
    expect(toggle.getAttribute("aria-description")).not.toContain("unseen output");
    await user.clear(filter);
    expect(screen.getByRole("button", { name: "Shell — Compile" }).getAttribute("aria-description")).toContain("Unseen output");
    expect(props.onSelect).not.toHaveBeenCalled();
    expect(props.onConnectHost).not.toHaveBeenCalled();
  });

  it("distinguishes host headings and interactive task names while keeping full labels", () => {
    const builder = { ...remoteHost, host_id: "builder", host_name: "Builder" };
    const task = interactiveTask();
    task.definition.name = "cargo test";
    const other = interactiveTask();
    other.task_id = "task-2";
    other.definition.name = "cargo-watch";
    other.active_run!.interactive!.session_id = "task-session-2";
    renderHostConnection(undefined, {
      targets: [remoteHost, builder],
      sessions: [{ ...session, target: remoteHost }, { ...secondSession, target: builder }],
      interactiveTasks: [task, other],
    });
    for (const [label, name, suffix] of [
      ["Collapse Build machine", "Build machine", "machine"],
      ["Collapse Builder", "Builder", "er"],
      ["cargo test — interactive task", "cargo test", "test"],
      ["cargo-watch — interactive task", "cargo-watch", "-watch"],
    ]) {
      const row = screen.getByRole("button", { name: label });
      expect(row.querySelector(".host-group-name, strong")?.textContent).toBe(name);
      expect(row.querySelector(".distinct-label > bdi")?.textContent?.trim()).toBe(suffix);
    }
  });

  it("highlights matching terms in each visible label with their original spelling", async () => {
    const name = "Cafe\u0301 logs";
    const remote = { ...session, target: remoteHost, name };
    renderHostConnection(undefined, {
      sessions: [remote],
      interactiveTasks: [interactiveTask()],
      shellStates: new Map([[sessionKey(remote), shellState]]),
    });
    const { user, filter } = await openFilter();
    await user.type(filter, "maCHine CAFÉ TEST ctmux");
    const host = screen.getByRole("button", { name: "Collapse Build machine" });
    expect(host.querySelector(".host-group-name mark")?.textContent).toBe("machine");
    const row = screen.getByRole("button", { name: `${shellState.cwd} — ${shellState.running_command} — ${name}` });
    expect(row.querySelector("strong mark")?.textContent).toBe("Cafe\u0301");
    expect(Array.from(row.querySelectorAll(".session-activity mark"), (mark) => mark.textContent))
      .toEqual(["test", "ctmux"]);
    expect(row.title).toBe(`${name}\n${shellState.cwd} — ${shellState.running_command}`);

    await user.clear(filter);
    expect(document.querySelector(".session-list mark")).toBeNull();
    await user.type(filter, "DEV serVER");
    const task = screen.getByRole("button", { name: "Dev server — interactive task" });
    expect(task.querySelector("strong mark")?.textContent).toBe("Dev server");
  });

  it("highlights a matching parent folder without changing the session path or accessible name", async () => {
    const directory = "~/Projects/client/src";
    const props = renderHostConnection(undefined, {
      sessions: [session],
      shellStates: new Map([[sessionKey(session), { ...shellState, cwd_display: directory }]]),
    });
    function highlighted(root = document.body) {
      const name = `${directory} — ${shellState.running_command} — first`;
      const row = within(root).getByRole("button", { name });
      const folder = row.querySelector<HTMLElement>(".session-directory")!;
      expect(folder.title).toBe(directory);
      expect(folder.textContent).toBe(directory);
      return folder.querySelector("mark")?.textContent;
    }
    const initial = document.createElement("div");
    initial.innerHTML = renderToStaticMarkup(<SessionSidebar {...props} />);
    expect(highlighted(initial)).toBeUndefined();

    const { user, filter } = await openFilter();
    await user.type(filter, "first PROjects");
    expect(highlighted()).toBe("Projects");
    await user.clear(filter);
    expect(highlighted()).toBeUndefined();
    await user.type(filter, "first");
    expect(highlighted()).toBeUndefined();
  });

  it("reveals a filtered selection made while hidden only once across sidebar toggles", async () => {
    const resized = mockListResizeObserver();
    const matches = Array.from({ length: 8 }, (_, index) => ({
      ...session, target: remoteHost, session_id: String(index), name: `Build ${index}`,
    }));
    const props = renderHostConnection(undefined, {
      sessions: [session, ...matches],
      selectedSessionKey: sessionKey(matches[0]),
    });
    const { list, place, resize } = listGeometry();
    resized();
    const { user, filter } = await openFilter();
    await user.type(filter, "build");
    place(screen.getByRole("button", { name: "Shell — Build 7" }).closest(".session-row")!, 320);

    resize(0);
    resized();
    props.update({ selectedSessionKey: sessionKey(matches[7]) });
    expect(list.scrollTop).toBe(0);
    resize(120);
    resized();
    expect(list.scrollTop).toBe(240);

    list.scrollTop = 40;
    fireEvent.scroll(list);
    resize(0);
    resized();
    resize(120);
    resized();
    expect(list.scrollTop).toBe(40);
    expect(filter.value).toBe("build");
  });

  it("temporarily reveals matches inside a collapsed host until the filter is cleared or closed", async () => {
    renderHostConnection(undefined, { sessions: [session, { ...secondSession, target: remoteHost }] });
    fireEvent.click(screen.getByRole("button", { name: "Collapse Build machine" }));
    const expectOriginalGroups = () => {
      expect(screen.getByRole("button", { name: "Expand Build machine", expanded: false })).toBeTruthy();
      expect(screen.queryByRole("button", { name: "Shell — second" })).toBeNull();
      expect(screen.getByRole("button", { name: "Shell — first" })).toBeTruthy();
    };
    expectOriginalGroups();

    const { user, trigger, filter } = await openFilter();
    await user.type(filter, "second");
    expect(screen.getByRole("button", { name: "Shell — second" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Shell — first" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Clear filter" }));
    expect(screen.getByRole("searchbox")).toHaveProperty("value", "");
    expectOriginalGroups();

    await user.type(filter, "second");
    expect(screen.getByRole("button", { name: "Shell — second" })).toBeTruthy();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("searchbox")).toBeNull();
    expect(document.activeElement).toBe(trigger);
    expectOriginalGroups();
  });

  it("moves between host headings and enters the first available session without switching tabs", async () => {
    const user = userEvent.setup();
    const busy = { ...secondSession, target: remoteHost };
    const ready = { ...listedOnlySession, target: remoteHost };
    const props = renderHostConnection(undefined, {
      sessions: [session, busy, ready], selectedSessionKey: sessionKey(session),
      closingTabKeys: new Set([sessionKey(busy)]),
    });
    const local = screen.getByRole("button", { name: "Collapse local" });
    const host = screen.getByRole("button", { name: "Collapse Build machine" });
    const row = screen.getByRole("button", { name: "Shell — first" });
    fireEvent.click(host);
    expect(document.activeElement).toBe(host);
    row.focus();
    await user.keyboard("{ArrowLeft}");
    expect(document.activeElement).toBe(local);
    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(host);
    expect(host.getAttribute("aria-expanded")).toBe("false");
    await user.keyboard("{ArrowRight}");
    expect(host.getAttribute("aria-expanded")).toBe("true");
    expect(document.activeElement).toBe(host);
    await user.keyboard("{ArrowRight}");
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Shell — listed-only" }));
    await user.keyboard("{ArrowLeft}{ArrowLeft}{ArrowLeft}");
    expect(host.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(host);
    await user.keyboard("{ArrowUp}");
    expect(document.activeElement).toBe(local);
    await user.keyboard("{ArrowRight}");
    expect(document.activeElement).toBe(row);
    expect(row.getAttribute("aria-current")).toBe("true");
    expect(props.onSelect).not.toHaveBeenCalled();
    expect(props.onConnectHost).not.toHaveBeenCalled();
    expect(props.onNewShell).not.toHaveBeenCalled();
  });

  it("keeps focus on headings when all rows are closing or New shell is disabled", async () => {
    const user = userEvent.setup();
    const props = renderHostConnection(undefined, {
      sessions: [session], closingSessionKeys: new Set([sessionKey(session)]), creating: true,
    });
    const local = screen.getByRole("button", { name: "Collapse local" });
    const empty = screen.getByRole("region", { name: "Build machine sessions" }).querySelector(".host-group-label");
    act(() => local.focus());
    await user.keyboard("{ArrowRight}{ArrowUp}");
    expect(document.activeElement).toBe(local);
    await user.keyboard("{End}{ArrowDown}{ArrowRight}");
    expect(document.activeElement).toBe(empty);
    await user.keyboard("{Home}");
    expect(document.activeElement).toBe(local);
    expect(props.onSelect).not.toHaveBeenCalled();
    expect(props.onConnectHost).not.toHaveBeenCalled();
    expect(props.onNewShell).not.toHaveBeenCalled();
  });

  it("moves between an empty host and New shell without starting a connection", async () => {
    const user = userEvent.setup();
    const props = renderHostConnection(undefined, { sessions: [session] });
    const group = screen.getByRole("region", { name: "Build machine sessions" });
    const host = group.querySelector<HTMLElement>(".host-group-label")!;
    const shell = screen.getByRole("button", { name: "New shell on Build machine" });
    const local = screen.getByRole("button", { name: "New shell on local" });
    expect(fireEvent.keyDown(local, { key: "ArrowLeft" })).toBe(true);
    act(() => host.focus());
    expect(fireEvent.keyDown(host, { key: "ArrowRight", shiftKey: true })).toBe(true);
    expect(document.activeElement).toBe(host);
    await user.keyboard("{ArrowRight}");
    expect(document.activeElement).toBe(shell);
    await user.keyboard("{ArrowLeft}");
    expect(document.activeElement).toBe(host);
    expect(props.onNewShell).not.toHaveBeenCalled();
    await user.keyboard("{ArrowRight}{Enter}");
    expect(props.onNewShell).toHaveBeenCalledExactlyOnceWith(remoteHost);
    expect(props.onConnectHost).not.toHaveBeenCalled();
    expect(props.onSelect).not.toHaveBeenCalled();
  });

  it.each([
    ["Host actions for Build machine", "menu"],
    ["Change color for Build machine", "dialog"],
  ])("dismisses %s before Escape returns to the terminal", async (name, role) => {
    const user = userEvent.setup();
    const leave = vi.fn();
    const props = renderHostConnection(undefined, { on_return_to_tab: leave });
    const trigger = screen.getByRole("button", { name });
    await user.click(trigger);
    expect(screen.getByRole(role)).toBeTruthy();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole(role)).toBeNull();
    expect(document.activeElement).toBe(trigger);
    expect(leave).not.toHaveBeenCalled();
    await user.keyboard("{Escape}");
    expect(leave).toHaveBeenCalledOnce();
    expect(props.onConnectHost).not.toHaveBeenCalled();
    expect(props.onSelect).not.toHaveBeenCalled();
  });

  it("dismisses host details before returning to the terminal and leaves other modified arrows alone", async () => {
    const user = userEvent.setup();
    const leave = vi.fn();
    renderHostConnection(undefined, { sessions: [session], on_return_to_tab: leave });
    const host = screen.getByRole("button", { name: "Collapse local" });
    listGeometry().place(host, 20);
    act(() => host.focus());
    for (const modifier of ["isComposing", "ctrlKey", "metaKey", "altKey", "shiftKey"]) {
      expect(fireEvent.keyDown(host, { key: "ArrowLeft", [modifier]: true })).toBe(true);
      if (modifier !== "shiftKey") expect(fireEvent.keyDown(host, { key: "ArrowDown", [modifier]: true })).toBe(true);
    }
    expect(host.getAttribute("aria-expanded")).toBe("true");
    expect(document.activeElement).toBe(host);
    expect(await screen.findByRole("tooltip")).toBeTruthy();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("tooltip")).toBeNull();
    expect(leave).not.toHaveBeenCalled();
    await user.keyboard("{Escape}");
    expect(leave).toHaveBeenCalledOnce();
  });

  it("keeps keyboard disclosure temporary while filtering a collapsed host", async () => {
    renderHostConnection();
    fireEvent.click(screen.getByRole("button", { name: "Collapse Build machine" }));
    const { user, filter } = await openFilter();
    await user.type(filter, "first{ArrowDown}{ArrowLeft}");
    const host = screen.getByRole("button", { name: "Collapse Build machine" });
    expect(document.activeElement).toBe(host);
    await user.keyboard("{ArrowLeft}");
    expect(host.getAttribute("aria-expanded")).toBe("false");
    await user.keyboard("{ArrowRight}{ArrowRight}");
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Shell — first" }));
    await user.keyboard("{Escape}");
    expect(screen.getByRole("button", { name: "Expand Build machine" })).toBeTruthy();
  });

  it("browses tasks and visible sessions without opening search or changing the active session", async () => {
    const user = userEvent.setup();
    const remote = { ...listedOnlySession, target: remoteHost, name: "Release" };
    const props = renderHostConnection(undefined, {
      sessions: [session, secondSession, remote], interactiveTasks: [interactiveTask()],
      closingSessionKeys: new Set([sessionKey(secondSession)]),
      selectedSessionKey: sessionKey(session), onSelectTask: vi.fn(),
    });
    const task = screen.getByRole("button", { name: "Dev server — interactive task" });
    const active = screen.getByRole("button", { name: "Shell — first" });
    const last = screen.getByRole("button", { name: "Shell — Release" });
    task.focus();
    await user.keyboard("{ArrowUp}{ArrowDown}");
    expect(document.activeElement).toBe(active);
    await user.keyboard("{ArrowDown}{ArrowDown}");
    expect(document.activeElement).toBe(last);
    await user.keyboard("{Home}");
    expect(document.activeElement).toBe(task);
    await user.keyboard("{End}");
    expect(document.activeElement).toBe(last);
    expect(fireEvent.keyDown(last, { key: "Escape" })).toBe(true);
    await user.click(screen.getByRole("button", { name: "Collapse Build machine" }));
    task.focus();
    await user.keyboard("{End}{ArrowDown}");
    expect(document.activeElement).toBe(active);
    expect(active.getAttribute("aria-current")).toBe("true");
    expect(screen.queryByRole("searchbox")).toBeNull();
    expect(props.onSelect).not.toHaveBeenCalled();
    expect(props.onConnectHost).not.toHaveBeenCalled();
    expect(props.onSelectTask).not.toHaveBeenCalled();
    await user.keyboard("{Enter}");
    expect(props.onSelect).toHaveBeenCalledExactlyOnceWith(session);
  });

  it("pages by visible row positions below the sticky host heading without activating a session", async () => {
    const user = userEvent.setup();
    const tops = [34, 64, 110, 156, 186, 232, 278];
    const sessions = tops.map((_, index) => ({ ...session, session_id: String(index), name: `Build ${index}` }));
    const props = renderHostConnection(undefined, { sessions, selectedSessionKey: sessionKey(sessions[0]) });
    const { list, place, pinHostHeader } = listGeometry(150);
    pinHostHeader(screen.getByRole("region", { name: "local sessions" }), 34);
    const rows = screen.getAllByRole("button", { name: /^Shell — Build / });
    rows.forEach((row, index) => {
      const height = (tops[index + 1] ?? 324) - tops[index];
      place(row, tops[index], height);
      place(row.closest(".session-row")!, tops[index], height);
    });
    rows[0].focus();
    const top = rows[0].getBoundingClientRect().top;
    await user.keyboard("{PageDown}");
    expect(document.activeElement).toBe(rows[2]);
    expect(list.scrollTop).toBe(76);
    expect(rows[2].getBoundingClientRect().top).toBe(top);
    for (const key of ["PageDown", "PageUp"]) {
      for (const modifier of ["ctrlKey", "metaKey", "altKey", "shiftKey", "isComposing"]) {
        expect(fireEvent.keyDown(rows[2], { key, [modifier]: true })).toBe(true);
      }
    }
    expect(document.activeElement).toBe(rows[2]);
    expect(list.scrollTop).toBe(76);
    await user.keyboard("{PageUp}");
    expect(document.activeElement).toBe(rows[0]);
    expect(list.scrollTop).toBe(0);
    expect(props.onSelect).not.toHaveBeenCalled();
    expect(props.onConnectHost).not.toHaveBeenCalled();
  });

  it("pages at least one available row past busy sessions and stops at a collapsed host", async () => {
    const user = userEvent.setup();
    const props = renderHostConnection(undefined, {
      sessions: [session, secondSession, listedOnlySession, { ...session, target: remoteHost, name: "hidden" }],
      interactiveTasks: [interactiveTask()], onSelectTask: vi.fn(),
      closingSessionKeys: new Set([sessionKey(session)]), closingTabKeys: new Set([sessionKey(secondSession)]),
    });
    fireEvent.click(screen.getByRole("button", { name: "Collapse Build machine" }));
    const { list, place, pinHostHeader } = listGeometry();
    pinHostHeader(screen.getByRole("region", { name: "local sessions" }), 32);
    const task = screen.getByRole("button", { name: "Dev server — interactive task" });
    place(task.closest(".session-group")!.querySelector("h3")!, 0, 30);
    const shells = screen.getAllByRole("button", { name: /^Shell — / });
    [task, ...shells].forEach((row, index) => {
      const top = [30, 112, 152, 192][index];
      place(row, top);
      place(row.closest(".session-row")!, top);
    });
    task.focus();
    await user.keyboard("{PageDown}");
    expect(document.activeElement).toBe(shells[2]);
    await user.keyboard("{PageDown}");
    expect(document.activeElement).toBe(shells[2]);
    await user.keyboard("{PageUp}");
    expect(document.activeElement).toBe(task);
    await user.keyboard("{PageUp}");
    expect(document.activeElement).toBe(task);
    expect(list.scrollTop).toBe(0);
    expect(props.onSelect).not.toHaveBeenCalled();
    expect(props.onSelectTask).not.toHaveBeenCalled();
    expect(props.onConnectHost).not.toHaveBeenCalled();
  });

  it("opens search from a row and returns to the same session after filtering it out", async () => {
    const user = userEvent.setup();
    const remote = { ...session, target: remoteHost };
    const props = renderHostConnection(undefined, { sessions: [session, secondSession, remote] });
    const trigger = screen.getByRole("button", { name: "Search hosts and sessions" });
    expect(trigger.getAttribute("aria-keyshortcuts")).toBe("/");
    const origin = () => within(screen.getByRole("region", { name: "Build machine sessions" }))
      .getByRole("button", { name: "Shell — first" });
    origin().focus();
    await user.keyboard("/");
    const field = screen.getByRole<HTMLInputElement>("searchbox");
    expect(document.activeElement).toBe(field);
    expect(field.value).toBe("");
    await user.keyboard("/");
    expect(field.value).toBe("/");
    await user.clear(field);
    await user.type(field, "second{ArrowDown}");
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Shell — second" }));
    expect(screen.queryByRole("region", { name: "Build machine sessions" })).toBeNull();
    await user.keyboard("/");
    expect(document.activeElement).toBe(field);
    expect(field.value).toBe("second");
    await user.keyboard("{Escape}");
    expect(document.activeElement).toBe(origin());
    expect(props.onSelect).not.toHaveBeenCalled();
    expect(props.onConnectHost).not.toHaveBeenCalled();
  });

  it("restores the collapsed host or task that opened search without activating it", async () => {
    const user = userEvent.setup();
    const props = renderHostConnection(undefined, {
      sessions: [session, { ...secondSession, target: remoteHost }],
      interactiveTasks: [interactiveTask()], onSelectTask: vi.fn(),
    });
    await user.click(screen.getByRole("button", { name: "Collapse Build machine" }));
    for (const name of ["Expand Build machine", "Dev server — interactive task"]) {
      screen.getByRole("button", { name }).focus();
      await user.keyboard("/first{ArrowDown}");
      expect(document.activeElement).toBe(screen.getByRole("button", { name: "Shell — first" }));
      await user.keyboard("{Escape}");
      expect(document.activeElement).toBe(screen.getByRole("button", { name }));
    }
    expect(props.onSelectTask).not.toHaveBeenCalled();
    expect(props.onConnectHost).not.toHaveBeenCalled();
  });

  it("reveals a new selection instead of returning focus to the previous row", async () => {
    const user = userEvent.setup();
    const props = renderHostConnection(undefined, {
      sessions: [session, secondSession, listedOnlySession], selectedSessionKey: sessionKey(session),
    });
    const { list, place } = listGeometry();
    screen.getByRole("button", { name: "Shell — second" }).focus();
    await user.keyboard("/listed");
    place(screen.getByRole("button", { name: "Shell — listed-only" }).closest(".session-row")!, 208);
    props.update({ selectedSessionKey: sessionKey(listedOnlySession) });
    await user.keyboard("{Escape}");
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Search hosts and sessions" }));
    expect(list.scrollTop).toBe(128);
    expect(props.onSelect).not.toHaveBeenCalled();
  });

  it("falls back to the search trigger when its original row disappears", async () => {
    const user = userEvent.setup();
    const props = renderHostConnection(undefined, { sessions: [session, secondSession] });
    const row = screen.getByRole("button", { name: "Shell — second" });
    row.focus();
    expect(fireEvent.keyDown(row, { key: "/", isComposing: true })).toBe(true);
    expect(fireEvent.keyDown(row, { key: "/", ctrlKey: true })).toBe(true);
    expect(screen.queryByRole("searchbox")).toBeNull();
    await user.keyboard("/first");
    props.update({ sessions: [session] });
    await user.keyboard("{Escape}");
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Search hosts and sessions" }));
  });

  it("leaves action buttons, composition, modifier shortcuts and search editing keys alone", async () => {
    renderHostConnection(undefined, { sessions: [session, secondSession] });
    const action = screen.getByRole("button", { name: "New shell on local" });
    action.focus();
    for (const key of ["ArrowUp", "ArrowDown", "Home", "End"]) {
      expect(fireEvent.keyDown(action, { key })).toBe(true);
      expect(document.activeElement).toBe(action);
    }
    const row = screen.getByRole("button", { name: "Shell — first" });
    row.focus();
    expect(fireEvent.keyDown(row, { key: "End", ctrlKey: true })).toBe(true);
    expect(fireEvent.keyDown(row, { key: "ArrowDown", isComposing: true })).toBe(true);
    expect(document.activeElement).toBe(row);
    const { user, filter } = await openFilter();
    await user.type(filter, "local{Home}");
    expect(filter.selectionStart).toBe(0);
    await user.keyboard("{End}");
    expect(filter.selectionStart).toBe(5);
    expect(document.activeElement).toBe(filter);
  });

  it("moves between the filter and the first enabled result without starting an SSH session", async () => {
    const closing = { ...session, target: remoteHost, name: "deploy old" };
    const available = { ...secondSession, target: remoteHost, name: "deploy logs" };
    const props = renderHostConnection(undefined, {
      sessions: [listedOnlySession, closing, available],
      closingSessionKeys: new Set([sessionKey(closing)]),
    });
    const { user, filter } = await openFilter();
    await user.type(filter, "deploy{Enter}");
    expect(document.activeElement).toBe(filter);
    expect(screen.getByRole("button", { name: "Shell — deploy old" })).toHaveProperty("disabled", true);
    const result = screen.getByRole("button", { name: "Shell — deploy logs" });
    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(result);
    await user.keyboard("{ArrowUp}");
    expect(document.activeElement).toBe(filter);
    expect(filter.value).toBe("deploy");
    expect(props.onSelect).not.toHaveBeenCalled();
    expect(props.onConnectHost).not.toHaveBeenCalled();
    expect(props.onNewShell).not.toHaveBeenCalled();
  });

  it("keeps keyboard search results visible below the sticky host heading without activating them", async () => {
    const props = renderHostConnection(undefined, {
      sessions: [session, secondSession].map((item) => ({ ...item, target: remoteHost })),
    });
    const { user, filter } = await openFilter();
    await user.type(filter, "build");
    const { list, place, pinHostHeader } = listGeometry();
    pinHostHeader(screen.getByRole("region", { name: "Build machine sessions" }), 38);
    const first = screen.getByRole("button", { name: "Shell — first" });
    const second = screen.getByRole("button", { name: "Shell — second" });
    place(first.closest(".session-row")!, 150);
    place(second.closest(".session-row")!, 202);

    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(first);
    expect(list.scrollTop).toBe(70);
    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(second);
    expect(list.scrollTop).toBe(122);
    await user.keyboard("{ArrowUp}");
    expect(document.activeElement).toBe(first);
    expect(list.scrollTop).toBe(112);
    expect(props.onSelect).not.toHaveBeenCalled();
    expect(props.onConnectHost).not.toHaveBeenCalled();
  });

  it("keeps an empty result visible when Escape is part of IME composition", async () => {
    const props = renderHostConnection();
    const { user, trigger, filter } = await openFilter();
    await user.type(filter, "absent-session");
    expect(screen.getByText("No matching hosts or sessions")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Shell — first" })).toBeNull();
    fireEvent.keyDown(filter, { key: "Escape", code: "Escape", isComposing: true });
    expect(document.activeElement).toBe(filter);
    expect(filter.value).toBe("absent-session");
    await user.keyboard("{ArrowDown}{Enter}");
    expect(document.activeElement).toBe(filter);
    expect(props.onSelect).not.toHaveBeenCalled();
    expect(props.onConnectHost).not.toHaveBeenCalled();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("searchbox")).toBeNull();
    expect(document.activeElement).toBe(trigger);
    expect(screen.getByRole("button", { name: "Shell — first" })).toBeTruthy();
  });

  it("keeps empty hosts static and their actions accessible", async () => {
    const user = userEvent.setup();
    const props = renderHostConnection(undefined, { sessions: [] });
    for (const name of ["local", "Build machine"]) {
      const group = screen.getByRole("region", { name: `${name} sessions` });
      expect(group.querySelector(".host-group-toggle")).toBeNull();
      expect(group.querySelector(".host-group-children")).toBeNull();
      expect(group.querySelector(".host-group-count")).toBeNull();
      await user.click(within(group).getByRole("button", { name: `New shell on ${name}` }));
    }
    expect(screen.queryByText("No known sessions")).toBeNull();
    expect(props.onNewShell).toHaveBeenNthCalledWith(1, session.target);
    expect(props.onNewShell).toHaveBeenNthCalledWith(2, remoteHost);
    await user.click(openHostActions().getByRole("menuitem", { name: "Connect to Build machine" }));
    expect(props.onConnectHost).toHaveBeenCalledWith(remoteHost);
  });

  it("offers import and reordering on an empty local host, including from the keyboard", async () => {
    const user = userEvent.setup();
    const props = renderHostConnection(undefined, {
      connectableHostKeys: new Set([targetKey(remoteHost)]), onPortForward: vi.fn(), onHostSettings: vi.fn(),
    });
    const actions = openHostActions("local");
    expect(actions.getAllByRole("menuitem")).toHaveLength(3);
    expect(actions.getByRole("menuitem", { name: "Move up" })).toHaveProperty("disabled", true);
    expect(actions.getByRole("menuitem", { name: "Move down" })).toHaveProperty("disabled", false);
    await user.keyboard("{Escape}");
    const heading = screen.getByLabelText("Local");
    act(() => heading.focus());
    await user.keyboard("{Shift>}{F10}{/Shift}");
    expect(document.activeElement).toBe(screen.getByRole("menuitem", { name: "Add existing session" }));
    expect(props.onAddExisting).not.toHaveBeenCalled();
    await user.keyboard("{Enter}");
    expect(props.onAddExisting).toHaveBeenCalledExactlyOnceWith(session.target);
    expect(document.activeElement).toBe(heading);
    expect(props.onConnectHost).not.toHaveBeenCalled();
    expect(props.onNewShell).not.toHaveBeenCalled();
  });

  it("offers import before disconnect on a collapsed SSH host without changing its disclosure", async () => {
    const user = userEvent.setup();
    const props = renderHostConnection({ state: "connected", method_names: ["Direct"], message: null });
    const host = screen.getByRole("button", { name: "Collapse Build machine" });
    await user.click(host);
    fireEvent.contextMenu(host);
    const add = screen.getByRole("menuitem", { name: "Add existing session" });
    expect(document.activeElement).toBe(add);
    expect(props.onAddExisting).not.toHaveBeenCalled();
    await user.click(add);
    expect(props.onAddExisting).toHaveBeenCalledExactlyOnceWith(remoteHost);
    expect(host.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(host);
    expect(props.onDisconnectHost).not.toHaveBeenCalled();
    expect(props.onConnectHost).not.toHaveBeenCalled();
    expect(props.onSelect).not.toHaveBeenCalled();
  });

  it("keeps New shell inline and puts SSH controls in a single keyboard-accessible menu", async () => {
    const user = userEvent.setup();
    const onPortForward = vi.fn();
    const props = renderHostConnection(undefined, { onPortForward, onHostSettings: vi.fn() });
    const shell = screen.getByRole("button", { name: "New shell on Build machine" });
    const more = screen.getByRole("button", { name: "Host actions for Build machine" });
    expect(within(shell.closest<HTMLElement>(".host-group-actions")!).getAllByRole("button")).toEqual([shell, more]);
    expect(more.getAttribute("aria-haspopup")).toBe("menu");
    expect(more.getAttribute("aria-expanded")).toBe("false");
    await user.click(more);
    const actions = within(screen.getByRole("menu", { name: "Host actions for Build machine" }));
    expect(more.getAttribute("aria-expanded")).toBe("true");
    expect(document.activeElement).toBe(actions.getByRole("menuitem", { name: "Connect to Build machine" }));
    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(actions.getByRole("menuitem", { name: "Add existing session" }));
    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(actions.getByRole("menuitem", { name: "Port forwarding for Build machine" }));
    await user.keyboard("{Enter}");
    expect(onPortForward).toHaveBeenCalledExactlyOnceWith(remoteHost);
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(more);
    expect(more.getAttribute("aria-expanded")).toBe("false");
    expect(props.onConnectHost).not.toHaveBeenCalled();
    expect(props.onNewShell).not.toHaveBeenCalled();
    expect(props.onSelect).not.toHaveBeenCalled();
  });

  it.each([false, true])("opens actions without toggling the host heading (has sessions: %s)", async (has_sessions) => {
    const user = userEvent.setup();
    const props = renderHostConnection(undefined, {
      sessions: has_sessions ? [{ ...session, target: remoteHost }] : [],
    });
    const group = screen.getByRole("region", { name: "Build machine sessions" });
    const heading = group.querySelector<HTMLElement>(".host-group-toggle, .host-group-label")!;
    const { place } = listGeometry();
    place(heading, 0, 32);
    place(heading.closest(".host-group-header")!, 0, 32);
    const connect = () => screen.getByRole("menuitem", { name: "Connect to Build machine" });
    act(() => heading.focus());
    expect(await screen.findByRole("tooltip")).toBeTruthy();
    await user.keyboard("{Shift>}{F10}{/Shift}");
    expect(document.activeElement).toBe(connect());
    expect(screen.queryByRole("tooltip")).toBeNull();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(heading);
    fireEvent.contextMenu(heading);
    await user.click(connect());
    expect(props.onConnectHost).toHaveBeenCalledExactlyOnceWith(remoteHost);
    expect(heading.getAttribute("aria-expanded")).toBe(has_sessions ? "true" : null);
    expect(props.onNewShell).not.toHaveBeenCalled();
    expect(props.onSelect).not.toHaveBeenCalled();
  });

  it("uses host colors and shell or actual split-layout icons", () => {
    renderHostConnection(undefined, {
      sessions: [session, { ...secondSession, target: remoteHost }],
      shellStates: new Map([[sessionKey(session), shellState]]),
      session_layouts: new Map([[sessionKey({ ...secondSession, target: remoteHost }), {
        kind: "split", axis: "horizontal", children: [
          { kind: "terminal", terminal_id: "left" },
          { kind: "terminal", terminal_id: "right" },
        ],
      }]]),
    });
    expect(screen.getByRole("img", { name: "Zsh session" })).toBeTruthy();
    expect(screen.getByRole("img", { name: "2-pane session layout" })).toBeTruthy();
    expect(screen.getByRole("img", { name: "Zsh session" }).closest("button")?.getAttribute("aria-description")).toBe("Zsh session · Last seen running");
    expect(screen.getByRole("button", { name: "Shell — second" }).getAttribute("aria-description")).toBe("2-pane session layout · Last seen running");
    for (const target of [session.target, remoteHost]) {
      const group = screen.getByRole("region", { name: `${target.kind === "local" ? "local" : "Build machine"} sessions` });
      const expected = document.createElement("span");
      if (target.kind === "local") {
        expected.style.background = hostColor(target);
        expect((group.querySelector(".host-color-dot") as HTMLElement).style.background).toBe(expected.style.background);
      } else {
        expected.style.color = hostColor(target);
        expect((group.querySelector(".host-color-dot") as HTMLElement).style.color).toBe(expected.style.color);
      }
    }
  });

  it("marks empty-host lookup warnings on the name without adding a status row", () => {
    const message = "Timed out listing sessions.";
    renderHostConnection({ state: "connected", method_names: ["Direct"], message: null }, {
      sessions: [], targetErrors: new Map([[targetKey(remoteHost), errorDetails({ code: "timeout", message })]]),
    });
    const status = screen.getByRole("status", { name: "Host connection for Build machine: Session lookup failed" });
    expect(status.textContent).toBe("Build machine");
    expect(status.getAttribute("data-tone")).toBe("warning");
    expect(status.getAttribute("data-connected")).toBe("true");
    expect(status.getAttribute("aria-description")).toContain(`Sessions: ${message}`);
    expect(document.querySelector(".host-session-error, .host-connection-status")).toBeNull();
    expect(screen.getByRole("region", { name: "Build machine sessions" }).querySelector(".host-group-toggle")).toBeNull();
  });

  it("changes color without toggling the host or its session selection", async () => {
    const user = userEvent.setup();
    const on_host_color_change = vi.fn();
    renderHostConnection(undefined, { on_host_color_change, host_colors: { build: "#91b7f2" } });
    const expand = screen.getByRole("button", { name: "Collapse Build machine" });
    const picker = screen.getByRole("button", { name: "Change color for Build machine" });
    expect(expand.contains(picker)).toBe(false);
    await user.click(picker);
    await user.click(screen.getByRole("button", { name: "Coral" }));
    expect(on_host_color_change).toHaveBeenCalledExactlyOnceWith("build", "#f18f8f");
    expect(expand.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByRole("button", { name: "Shell — first" })).toBeTruthy();
  });

  it("keeps Local as a fixed white dot even if an old preference is present", () => {
    renderHostConnection(undefined, { host_colors: { local: "#91b7f2" } });
    expect(screen.queryByRole("button", { name: "Change color for Local" })).toBeNull();
    const group = screen.getByRole("region", { name: "local sessions" });
    expect(group.querySelector<HTMLElement>(".host-color-dot")?.style.background).toBe("rgb(255, 255, 255)");
  });

  it.each([
    ["connect", "pending", "Connecting…"],
    ["disconnect", "pending", "Disconnecting…"],
    ["connect", "failed", "Connect failed"],
  ] as const)("colors the host name for %s/%s and keeps operation text in its details", (kind, state, label) => {
    renderHostConnection({
      state: "checking", method_names: [], message: null,
      operation: { kind, state, method_name: "Office", message: "Waiting for the SSH connection" },
    });
    const status = screen.getByRole("status", { name: `Host connection for Build machine: ${label}` });
    expect(status.textContent).toBe("Build machine");
    expect(status.getAttribute("data-tone")).toBe(state === "failed" ? "error" : "warning");
    expect(document.querySelector(".host-connection-status")).toBeNull();
    expect(status.getAttribute("aria-description")).toContain("Checking SSH…");
    expect(status.getAttribute("aria-description")).toContain("Office");
    expect(status.getAttribute("aria-description")).toContain("Waiting for the SSH connection");
  });

  it("describes the active session and unseen output separately from the collapsed host total", () => {
    vi.useFakeTimers();
    const active = { ...secondSession, target: remoteHost, name: "Release logs" };
    const background = { ...session, target: remoteHost };
    renderHostConnection({ state: "connected", method_names: ["Office"], message: null }, {
      sessions: [background, active],
      hosts: [{ ...hostFromTarget(remoteHost), source: "tailscale" }],
      selectedSessionKey: sessionKey(active),
      openTabKeys: new Set([sessionKey(background), sessionKey(active)]),
      unseen_output_keys: new Set([sessionKey(background)]),
    });
    expect(document.querySelector(".host-group-unseen")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Collapse Build machine" }));
    const trigger = screen.getByRole("button", { name: "Expand Build machine" });
    expect(trigger.querySelector(".host-group-count")?.textContent).toBe("2");
    expect(trigger.querySelector(".host-group-unseen")?.textContent).toBe("1 new");
    expect(trigger.getAttribute("aria-description")).toContain("1 tab with unseen output");
    expect(trigger.getAttribute("aria-description")).toContain("Discovered from Tailscale");
    const { place } = listGeometry();
    place(trigger, 0, 38);
    place(trigger.closest(".host-group-header")!, 0, 38);
    act(() => trigger.focus());
    act(() => vi.advanceTimersByTime(400));
    const card = screen.getByRole("tooltip");
    expect(trigger.getAttribute("aria-describedby")).toBe(card.id);
    expect(card.textContent).toContain("Office");
    expect(card.textContent).toContain(active.name);
    expect(card.textContent).toContain("Discovered from Tailscale");
    expect(card.textContent).toContain("1 tab with unseen output");
  });

  it.each([false, true])("opens host details on keyboard focus with sessions present=%s", (has_sessions) => {
    vi.useFakeTimers();
    renderHostConnection({ state: "connected", method_names: ["Office"], message: null }, {
      sessions: has_sessions ? [{ ...session, target: remoteHost }] : [],
    });
    const group = screen.getByRole("region", { name: "Build machine sessions" });
    const trigger = group.querySelector<HTMLElement>(".host-group-toggle, .host-group-label")!;
    Object.defineProperty(trigger, "getBoundingClientRect", { value: () => new DOMRect(10, 20, 180, 30) });
    Object.defineProperty(group.querySelector(".host-group-header"), "getBoundingClientRect", { value: () => new DOMRect(10, 20, 220, 30) });
    expect(screen.queryByRole("tooltip")).toBeNull();
    expect(within(group).getByText("SSH connected")).toBeTruthy();
    act(() => trigger.focus());
    act(() => vi.advanceTimersByTime(400));
    const card = screen.getByRole("tooltip");
    expect(card.textContent).toContain("SSH connected");
    expect(card.textContent).toContain("Office");
    expect(card.textContent).toContain("remote-1");
    expect(trigger.getAttribute("aria-describedby")).toBe(card.id);
    expect(trigger.hasAttribute("title")).toBe(false);
    fireEvent.keyDown(trigger, { key: "Escape" });
    expect(screen.queryByRole("tooltip")).toBeNull();
  });

  it("keeps unavailable host settings accessible while disabling new shells", async () => {
    const user = userEvent.setup();
    const target = { ...remoteHost, unavailable: "Restore this host" };
    const onHostSettings = vi.fn();
    renderHostConnection(undefined, {
      targets: [target], hosts: [{ ...hostFromTarget(target), source: "unavailable" }], onHostSettings,
    });
    expect((screen.getByRole("button", { name: "New shell on Build machine" }) as HTMLButtonElement).disabled).toBe(true);
    const actions = openHostActions();
    expect(actions.getByRole("menuitem", { name: "Connect to Build machine" })).toHaveProperty("disabled", true);
    expect(actions.getByRole("menuitem", { name: "Add existing session" })).toHaveProperty("disabled", true);
    expect(document.activeElement).toBe(actions.getByRole("menuitem", { name: "Host settings for Build machine" }));
    await user.keyboard("{Enter}");
    expect(onHostSettings).toHaveBeenCalledWith(target);
  });


  it.each(["idle", "connecting", "reconnecting", "retry_wait", "disconnected", "error", "ended"] as const)(
    "shows compact observed age alongside the %s connection state", (phase) => {
      vi.useFakeTimers();
      vi.setSystemTime("2026-10-01T12:00:00.000Z");
      const known = { ...session, last_seen_at_ms: Date.parse("2026-10-01T10:00:00.000Z") };
      renderHostConnection(undefined, {
        sessions: [known],
        attachmentStates: new Map([[sessionKey(known), { ...initialAttachmentState(), phase, session: known }]]),
      });
      const row = screen.getByRole("button", { name: "Shell — first" });
      const age = within(row).getByText("2h ago");
      expect(age.tagName).toBe("TIME");
      expect(age.closest(".session-age")?.parentElement).toBe(row.querySelector("small"));
      expect(age.closest(".session-detail-label")).toBeNull();
      expect(age.getAttribute("datetime")).toBe("2026-10-01T10:00:00.000Z");
      expect(age.title).toBe("Last observed by this app: 2026-10-01T10:00:00.000Z");
      expect(row.getAttribute("aria-description")).toContain(age.title);
      expect(row.querySelector(".session-status")?.getAttribute("data-status")).toBe(phase);
      expect(row.querySelector("small")?.title).toContain("80×24");
      expect(row.textContent).not.toContain("80×24");
      expect(row.textContent).not.toContain("Seen 2h ago");
      expect(row.textContent).not.toContain("Last seen 2h ago");
    },
  );

  it("keeps attached metadata without an age or relative-time timer", () => {
    vi.useFakeTimers();
    vi.setSystemTime("2026-10-01T12:00:00.000Z");
    const known = { ...session, last_seen_at_ms: Date.parse("2026-10-01T10:00:00.000Z") };
    renderHostConnection(undefined, {
      sessions: [known],
      attachmentStates: new Map([[sessionKey(known), { ...initialAttachmentState(), phase: "attached", session: known }]]),
    });
    const row = screen.getByRole("button", { name: "Shell — first" });
    expect(within(row).getByLabelText("Attached").getAttribute("title")).toContain("80×24");
    expect(row.querySelector("time")).toBeNull();
    expect(within(row).getByText("Attached").getAttribute("data-status")).toBe("attached");
    expect(vi.getTimerCount()).toBe(0);
  });

  it("does not present restored placeholder dimensions or invent last-seen time", () => {
    vi.useFakeTimers();
    renderHostConnection(undefined, { sessions: [session, { ...secondSession, last_seen_at_ms: NaN }] });
    for (const name of ["first", "second"]) {
      const row = screen.getByRole("button", { name: `Shell — ${name}` });
      expect(row.querySelector("time")).toBeNull();
      expect(row.querySelector("small")?.title).not.toContain("80×24");
      expect(row.getAttribute("aria-description")).toBe("Terminal session · Last seen running");
    }
    expect(vi.getTimerCount()).toBe(0);
  });

  it("preserves unknown size provenance even when a last-seen timestamp is saved", () => {
    vi.useFakeTimers();
    vi.setSystemTime("2026-10-01T12:00:00.000Z");
    renderHostConnection(undefined, { sessions: [{
      ...session, terminal_size_known: false, last_seen_at_ms: Date.parse("2026-10-01T10:00:00.000Z"),
    }] });
    const row = screen.getByRole("button", { name: "Shell — first" });
    expect(within(row).getByText("2h ago")).toBeTruthy();
    expect(row.querySelector("small")?.title).not.toContain("80×24");
  });

  it("refreshes every unattached age with one sidebar timer and releases it on close", () => {
    vi.useFakeTimers();
    vi.setSystemTime("2026-10-01T12:00:00.000Z");
    renderHostConnection(undefined, { sessions: [
      { ...session, last_seen_at_ms: Date.parse("2026-10-01T11:00:30.000Z") },
      { ...secondSession, last_seen_at_ms: Date.parse("2026-10-01T10:00:30.000Z") },
    ] });
    expect(screen.getByText("59m ago")).toBeTruthy();
    expect(screen.getByText("1h ago")).toBeTruthy();
    expect(vi.getTimerCount()).toBe(1);
    act(() => vi.advanceTimersByTime(60_000));
    expect(screen.queryByText("59m ago")).toBeNull();
    expect(screen.getByText("1h ago")).toBeTruthy();
    expect(screen.getByText("2h ago")).toBeTruthy();
    cleanup();
    expect(vi.getTimerCount()).toBe(0);
  });

  it.each([
    [{ state: "available", reason: null }, "SSH available"],
    [{ state: "unavailable", reason: "connection_refused" }, "SSH unavailable"],
    [{ state: "not_checked", reason: "vpn_disconnected" }, "VPN disconnected"],
    [{ state: "not_checked", reason: "route_requires_connection" }, "SSH not checked"],
    [{ state: "unknown", reason: "check_failed" }, "SSH reachability unknown"],
  ] as const)("shows %s reachability without granting connected controls", async (evidence, label) => {
    const user = userEvent.setup();
    const reachability: HostReachabilityObservation = { ...evidence, method_names: evidence.state === "available" ? ["Direct"] : [], message: "Reachability details", checked_at_ms: 1 };
    const props = renderHostConnection({ state: "disconnected", method_names: [], message: "Disconnected manually. Connect this host to resume.",
      manually_disconnected: true, reachability });
    const status = screen.getByRole("status", { name: "Host connection for Build machine: Disconnected manually" });
    expect(status.textContent).toBe("Build machine");
    expect(status.getAttribute("aria-description")).toContain("Reachability details");
    expect(status.getAttribute("aria-description")).toContain("Disconnected manually");
    expect(status.getAttribute("aria-description")).toContain(label);
    expect(status.getAttribute("data-tone")).toBe(evidence.state === "available" ? "normal" : "muted");
    if (evidence.state === "available") {
      expect(status.getAttribute("aria-description")).toContain("Authentication has not been checked");
      expect(status.getAttribute("data-connected")).toBe("false");
    }
    const actions = openHostActions();
    expect(actions.queryByRole("menuitem", { name: "Disconnect host Build machine" })).toBeNull();
    await user.click(actions.getByRole("menuitem", { name: "Connect to Build machine" }));
    expect(props.onConnectHost).toHaveBeenCalledExactlyOnceWith(remoteHost);
  });

  it("keeps a confirmed SSH connection above a failed reachability probe", () => {
    renderHostConnection({ state: "connected", method_names: ["Direct"], message: null,
      reachability: { state: "unavailable", reason: "timed_out", method_names: [], message: null, checked_at_ms: 1 } });
    const status = screen.getByRole("status", { name: "Host connection for Build machine: SSH connected" });
    expect(status.getAttribute("aria-description")).toContain("does not freshly verify remote responsiveness");
    expect(openHostActions().getByRole("menuitem", { name: "Disconnect host Build machine" })).toBeDefined();
  });

  it.each(["inspection", "attachment"])("keeps a timed-out %s separate from an open SSH connection", (source) => {
    const remoteSession = { ...session, target: remoteHost };
    const failure = { code: "remote_connection_timeout", message: "Timed out opening the remote ctmux service over SSH. Try again." };
    renderHostConnection({ state: "connected", method_names: ["Direct"], message: null }, {
      targetErrors: source === "inspection" ? new Map([[targetKey(remoteHost), failure]]) : new Map(),
      attachmentStates: source === "attachment" ? new Map([[sessionKey(remoteSession), {
        ...initialAttachmentState(), session: remoteSession, phase: "retry_wait",
        error_code: failure.code, message: failure.message,
      }]]) : new Map(),
    });
    const status = screen.getByRole("status", { name: `Host connection for Build machine: ${source === "inspection" ? "Session lookup failed" : "SSH connected"}` });
    if (source === "inspection") expect(status.getAttribute("aria-description")).toContain(`Sessions: ${failure.message}`);
    else expect(status.getAttribute("aria-description")).not.toContain(failure.message);
    expect(status.getAttribute("aria-description")).toContain("local SSH control connection is open");
    expect(openHostActions().getByRole("menuitem", { name: "Disconnect host Build machine" })).toBeDefined();
    expect(status.getAttribute("data-connected")).toBe("true");
  });

  it.each([
    ["reconnecting", null, "Reconnecting…"],
    ["error", "automatic_reconnect_timeout", "Reconnect failed"],
  ] as const)("keeps a %s attachment status on its session row", (phase, error_code, label) => {
    const remoteSession = { ...session, target: remoteHost };
    renderHostConnection({ state: "connected", method_names: ["Direct"], message: null }, {
      attachmentStates: new Map([[sessionKey(remoteSession), {
        ...initialAttachmentState(), session: remoteSession, phase, error_code,
      }]]),
    });
    expect(screen.getByRole("status", { name: "Host connection for Build machine: SSH connected" })).toBeTruthy();
    expect(screen.getByText(label)).toBeTruthy();
    expect(openHostActions().getByRole("menuitem", { name: "Disconnect host Build machine" })).toBeTruthy();
  });

  it("keeps SSH connected when one session attaches and another fails to reconnect", () => {
    const attached = { ...session, target: remoteHost };
    const failed = { ...attached, session_id: "failed-session", name: "second" };
    const message = "Automatic reconnect attempts stopped. Try reconnecting this session.";
    renderHostConnection({ state: "connected", method_names: ["Direct"], message: null }, {
      sessions: [attached, failed],
      attachmentStates: new Map([
        [sessionKey(attached), { ...initialAttachmentState(), session: attached, phase: "attached" }],
        [sessionKey(failed), { ...initialAttachmentState(), session: failed, phase: "error", error_code: "automatic_reconnect_timeout", message }],
      ]),
    });
    const host = screen.getByRole("status", { name: "Host connection for Build machine: SSH connected" });
    expect(host.getAttribute("data-connected")).toBe("true");
    expect(host.getAttribute("aria-description")).not.toContain(message);
    expect(within(screen.getByRole("region", { name: "Build machine sessions" })).getByText("SSH connected")).toBeTruthy();
    expect(screen.getByLabelText("Attached")).toBeTruthy();
    const failure = screen.getByText("Reconnect failed");
    expect(failure.closest(".session-details")?.getAttribute("title")).toContain(message);
    expect(screen.queryByText(/session needs attention/i)).toBeNull();
  });

  it("shows an available alternate route when the preferred Tailscale device is unavailable", async () => {
    const user = userEvent.setup();
    const target = { ...remoteHost, tailscale_node_id: "node-1", unavailable: TAILSCALE_UNAVAILABLE };
    const props = renderHostConnection({ state: "error", method_names: [], message: TAILSCALE_UNAVAILABLE,
      reachability: { state: "available", reason: null, method_names: ["Direct"], message: null, checked_at_ms: 1 } }, {
      targets: [target], connectableHostKeys: new Set([targetKey(target)]),
    });
    const status = screen.getByRole("status", { name: "Host connection for Build machine: Tailscale unavailable" });
    expect(status.getAttribute("aria-description")).toContain("Available methods: Direct");
    expect(status.getAttribute("aria-description")).toContain(TAILSCALE_UNAVAILABLE);
    const actions = openHostActions();
    expect(actions.queryByRole("menuitem", { name: "Disconnect host Build machine" })).toBeNull();
    await user.click(actions.getByRole("menuitem", { name: "Connect to Build machine" }));
    expect(props.onConnectHost).toHaveBeenCalledExactlyOnceWith(target);
  });

  it("marks virtual Tailscale provenance separately from SSH connection status and omits removal", () => {
    renderHostConnection({ state: "disconnected", method_names: [], message: null }, {
      hosts: [{ ...hostFromTarget(remoteHost), source: "tailscale" }],
    });
    expect(screen.getByText("Tailscale").title).toBe("Discovered from Tailscale; saved only when customized");
    expect(screen.getByRole("status", { name: "Host connection for Build machine: SSH disconnected" }).textContent).toBe("Build machine");
    expect(screen.queryByRole("button", { name: "Remove Build machine" })).toBeNull();
    expect(openHostActions().queryByRole("menuitem", { name: "Remove Build machine" })).toBeNull();
  });

  it("keeps name status available when collapsed and disconnects the host independently", async () => {
    const user = userEvent.setup();
    const props = renderHostConnection({
      state: "connected",
      method_names: ["Office network", "VPN"],
      message: null,
    });
    const status = screen.getByRole("status", {
      name: "Host connection for Build machine: SSH connected",
    });
    expect(status.textContent).toBe("Build machine");
    expect(status.getAttribute("aria-description")).toContain("Connected methods: Office network, VPN");
    expect(screen.getByRole("button", { name: "Change color for Build machine" }).getAttribute("data-connected")).toBe("true");
    expect(status.closest("button")?.getAttribute("aria-description")).toContain("SSH connected");

    await user.click(screen.getByRole("button", { name: "Collapse Build machine" }));
    expect(status.closest("[hidden]")).toBeNull();
    expect(screen.queryByRole("button", { name: "Shell — first" })).toBeNull();

    const actions = openHostActions();
    expect(actions.queryByRole("menuitem", { name: "Connect to Build machine" })).toBeNull();
    const disconnect = actions.getByRole("menuitem", { name: "Disconnect host Build machine" });
    expect(disconnect.title).toBe("Close the shared SSH connection and pause forwards. Remote sessions keep running.");
    await user.click(disconnect);
    expect(props.onDisconnectHost).toHaveBeenCalledExactlyOnceWith(remoteHost);
    expect(props.onDisconnect).not.toHaveBeenCalled();
    expect(props.onRequestClose).not.toHaveBeenCalled();
    expect(within(screen.getByRole("region", { name: "local sessions" })).queryByRole("status")).toBeNull();
    expect(openHostActions("local").queryByRole("menuitem", { name: /Disconnect host/ })).toBeNull();
  });

  it.each([
    [undefined, "Checking SSH…"],
    [{ state: "disconnected", method_names: [], message: null } as HostConnectionStatus, "SSH disconnected"],
  ])("does not infer a live connection from cached identity or running sessions (%s)", async (connection, label) => {
    const user = userEvent.setup();
    const props = renderHostConnection(connection);
    expect(screen.getByRole("status", { name: `Host connection for Build machine: ${label}` }).textContent).toBe("Build machine");
    const actions = openHostActions();
    expect(actions.queryByRole("menuitem", { name: "Disconnect host Build machine" })).toBeNull();
    await user.click(actions.getByRole("menuitem", { name: "Connect to Build machine" }));
    expect(props.onConnectHost).toHaveBeenCalledExactlyOnceWith(remoteHost);
  });

  it.each([
    ["connecting", "Connecting…", "Connect to Build machine"],
    ["disconnecting", "Disconnecting…", "Disconnect host Build machine"],
  ] as const)("blocks repeated actions while %s", async (state, label, actionLabel) => {
    const user = userEvent.setup();
    const props = renderHostConnection({ state, method_names: ["Office network"], message: null }, {
      connectableHostKeys: new Set([targetKey(remoteHost)]),
    });
    expect(screen.getByRole("status", { name: `Host connection for Build machine: ${label}` }).textContent).toBe("Build machine");
    const actions = openHostActions();
    const add = actions.getByRole("menuitem", { name: "Add existing session" });
    expect(add).toHaveProperty("disabled", true);
    await user.click(add);
    expect(props.onAddExisting).not.toHaveBeenCalled();
    const action = actions.getByRole("menuitem", { name: actionLabel }) as HTMLButtonElement;
    expect(action.disabled).toBe(true);
    await user.click(action);
    expect(props.onConnectHost).not.toHaveBeenCalled();
    expect(props.onDisconnectHost).not.toHaveBeenCalled();
  });

  it("blocks import during a pending operation even when the host still reports connected", () => {
    renderHostConnection({
      state: "connected", method_names: ["Direct"], message: null,
      operation: { kind: "disconnect", state: "pending", method_name: "Direct", message: null },
    });
    expect(openHostActions().getByRole("menuitem", { name: "Add existing session" })).toHaveProperty("disabled", true);
  });

  it("can disconnect known connected methods when another method reports an error", async () => {
    const user = userEvent.setup();
    const props = renderHostConnection({
      state: "error",
      method_names: ["Office network"],
      message: "VPN status check failed",
    });
    const status = screen.getByRole("status", { name: "Host connection for Build machine: Connection error" });
    expect(status.textContent).toBe("Build machine");
    expect(status.getAttribute("aria-description")).toContain("Office network");
    expect(status.getAttribute("aria-description")).toContain("VPN status check failed");
    await user.click(openHostActions().getByRole("menuitem", { name: "Disconnect host Build machine" }));
    expect(props.onDisconnectHost).toHaveBeenCalledExactlyOnceWith(remoteHost);
  });

  it("retains connected SSH and its controls when the preferred Tailscale route is unavailable", async () => {
    const user = userEvent.setup();
    const target = { ...remoteHost, tailscale_node_id: "node-1", unavailable: TAILSCALE_UNAVAILABLE };
    const props = renderHostConnection({
      state: "connected",
      method_names: ["Office network"],
      message: TAILSCALE_UNAVAILABLE,
      observation: {
        availability: "available", completeness: "partial", method_names: ["Office network"],
        failed_method_names: ["Tailscale"], message: TAILSCALE_UNAVAILABLE,
        checked_at_ms: 1, stale: false,
      },
    }, {
      targets: [target],
      targetErrors: new Map([[targetKey(target), errorDetails(TAILSCALE_UNAVAILABLE)]]),
    });
    const status = screen.getByRole("status", { name: "Host connection for Build machine: SSH connected" });
    expect(status.textContent).toBe("Build machine");
    expect(status.getAttribute("data-connected")).toBe("true");
    expect(status.getAttribute("aria-description")).toContain("Office network");
    expect(status.getAttribute("aria-description")).toContain("Some connection methods couldn't be checked.");
    expect(status.getAttribute("aria-description")).toContain("Status unknown for: Tailscale");
    expect(status.getAttribute("aria-description")).toContain(TAILSCALE_UNAVAILABLE);
    expect(screen.queryByText(TAILSCALE_UNAVAILABLE)).toBeNull();
    await user.click(openHostActions().getByRole("menuitem", { name: "Disconnect host Build machine" }));
    expect(props.onDisconnectHost).toHaveBeenCalledExactlyOnceWith(target);
  });

  it("offers reconnect after a connection error without an active method", async () => {
    const user = userEvent.setup();
    const props = renderHostConnection({ state: "error", method_names: [], message: "SSH connection lost" });
    const actions = openHostActions();
    expect(actions.queryByRole("menuitem", { name: "Disconnect host Build machine" })).toBeNull();
    await user.click(actions.getByRole("menuitem", { name: "Connect to Build machine" }));
    expect(props.onConnectHost).toHaveBeenCalledExactlyOnceWith(remoteHost);
  });

  it.each([
    { binding: {}, reason: "SSH config alias build-host is missing", label: "Unavailable" },
    { binding: { tailscale_node_id: "node-1" }, reason: TAILSCALE_UNAVAILABLE, label: "Tailscale unavailable" },
  ])("keeps an unavailable route disabled with its reason in the $label tooltip", async ({ binding, reason, label }) => {
    const user = userEvent.setup();
    const unavailable = { ...remoteHost, ...binding, unavailable: reason };
    const props = renderHostConnection(undefined, {
      targets: [unavailable],
      targetErrors: new Map([[targetKey(unavailable), errorDetails("Session listing failed")]]),
    });
    const status = screen.getByRole("status", { name: `Host connection for Build machine: ${label}` });
    expect(status.textContent).toBe("Build machine");
    expect(status.getAttribute("aria-description")).toContain(reason);
    expect(screen.queryByText(reason)).toBeNull();
    expect(status.getAttribute("aria-description")).toContain("Sessions: Session listing failed");
    expect(status.getAttribute("data-tone")).toBe("muted");
    expect(screen.queryByText("Session listing failed")).toBeNull();
    const connect = openHostActions().getByRole("menuitem", { name: "Connect to Build machine" }) as HTMLButtonElement;
    expect(connect.disabled).toBe(true);
    await user.click(connect);
    expect(props.onConnectHost).not.toHaveBeenCalled();
  });

  it.each([true, false])("uses saved host availability for Connect while retaining exact-route port availability (connectable: %s)", async (connectable) => {
    const user = userEvent.setup();
    const target = { ...remoteHost, ...(connectable ? { unavailable: "The preferred SSH alias is missing." } : {}) };
    const props = renderHostConnection(undefined, {
      targets: [target],
      connectableHostKeys: new Set(connectable ? [targetKey(target)] : []),
      onPortForward: vi.fn(),
    });
    const actions = openHostActions();
    const connect = actions.getByRole("menuitem", { name: "Connect to Build machine" });
    expect(actions.getByRole("menuitem", { name: "Port forwarding for Build machine" })).toHaveProperty("disabled", connectable);
    expect(actions.getByRole("menuitem", { name: "Add existing session" })).toHaveProperty("disabled", !connectable);
    expect(connect).toHaveProperty("disabled", !connectable);
    await user.click(connect);
    expect(props.onConnectHost).toHaveBeenCalledTimes(connectable ? 1 : 0);
    if (connectable) expect(props.onConnectHost).toHaveBeenCalledWith(target);
  });

  it("delegates close, add-host, and new-shell interactions without inline forms", () => {
    const markup = renderToStaticMarkup(
      <SessionSidebar
        targets={[session.target]}
        targetErrors={new Map()}
        sessions={[session]}
        shellStates={new Map()}
        selectedSessionKey={sessionKey(session)}
        openTabKeys={new Set([sessionKey(session)])}
        loading={false}
        creating={false}
        closingSessionKeys={new Set()}
        closingTabKeys={new Set()}
        onRefresh={vi.fn()}
        onSelect={vi.fn()}
        onNewShell={vi.fn()}
        onDisconnect={vi.fn()}
        onRequestClose={vi.fn()}
        onAddHost={vi.fn()}
        onConnectHost={vi.fn()}
        onAddExisting={vi.fn()}
        onForget={vi.fn()}
        can_rename={() => true}
        on_rename={vi.fn()}
      />,
    );

    expect(markup).toContain('aria-label="Session actions for first"');
    expect(markup).not.toContain('role="menuitem"');
    expect(markup).toContain('aria-label="Add or manage sessions"');
    expect(markup).not.toContain('aria-label="Add host with gateways"');
    expect(markup).not.toContain("session-close-confirmation");
    expect(markup).not.toContain("host-form");
    expect(markup).toContain("Add or manage sessions");
    expect(markup).not.toContain("<form");
  });

  it.each([
    ["unknown", "Saved"],
    ["running", "Last seen running"],
  ] as const)("pairs the %s session’s folder with its age and keeps status in the description", (status, label) => {
    vi.useFakeTimers();
    vi.setSystemTime("2026-10-01T12:00:00.000Z");
    const known: SessionSummary = { ...session, status, last_seen_at_ms: Date.parse("2026-10-01T10:00:00.000Z") };
    renderHostConnection(undefined, {
      sessions: [known],
      shellStates: new Map([[sessionKey(known), { ...shellState, cwd_display: "~/projects/web" }]]),
    });
    const row = screen.getByRole("button", { name: /projects\/web.*first/ });
    expect(row.querySelector("small")?.firstElementChild?.textContent).toBe("~/projects/web");
    expect(within(row).getByText("2h ago").tagName).toBe("TIME");
    expect(within(row).queryByText(label)).toBeNull();
    expect(row.getAttribute("aria-description")).toContain(label);
    expect(row.querySelector("small")?.title).toContain(label);
  });

  it("names the folder of an exited row even when only the display label survived", () => {
    const known: SessionSummary = { ...session, status: "exited" };
    const folder = { ...shellState, cwd: null, cwd_display: "~/last", running_command: null, shell_type: "unknown" as const };
    renderHostConnection(undefined, {
      sessions: [known], shellStates: new Map([[sessionKey(known), folder]]),
    });
    const row = screen.getByRole("button", { name: /~\/last.*first/ });
    expect(row.title).toContain("~/last");
    expect(row.querySelector(".session-directory")?.textContent).toBe("~/last");
    expect(row.querySelector(".session-activity")).toBeNull();
  });

  it("distinguishes a saved session from the SSH connection and keeps its full display path", () => {
    const known: SessionSummary = { ...session, target: remoteHost, status: "unknown" };
    const directory = "~/projects/workspace/frontend/src";
    renderHostConnection({ state: "connected", method_names: ["Direct"], message: null }, {
      sessions: [known],
      shellStates: new Map([[sessionKey(known), { ...shellState, cwd_display: directory }]]),
    });
    expect(screen.getByRole("status", { name: "Host connection for Build machine: SSH connected" })).toBeTruthy();
    const row = screen.getByRole("button", { name: /frontend\/src.*first/ });
    expect(within(row).getByText("Saved")).toBeTruthy();
    const hint = "This session has not been checked since it was restored.";
    expect(row.getAttribute("aria-description")).toContain(`Saved · ${hint}`);
    expect(row.querySelector("small")?.title).toContain(hint);
    const folder = row.querySelector(".session-directory");
    expect(folder?.getAttribute("title")).toBe(directory);
    const path = folder?.querySelector('bdi[dir="ltr"]');
    expect(path?.textContent).toBe(directory);
    expect(Array.from(path?.children ?? [], (part) => part.textContent)).toEqual(["~", "/projects", "/workspace", "/frontend"]);
    expect(path?.lastChild?.nodeType).toBe(Node.TEXT_NODE);
    expect(path?.lastChild?.textContent).toBe("/src");
  });

  it("shows the session name, running command, and working directory", () => {
    renderHostConnection(undefined, {
      sessions: [session],
      shellStates: new Map([[sessionKey(session), shellState]]),
    });
    const fullTitle = "/workspace/project/apps/desktop — cargo test -p ctmux-app";
    const row = screen.getByRole("button", { name: `${fullTitle} — first` });
    expect(row.title).toBe(`first\n${fullTitle}`);
    expect(row.querySelector("strong")?.textContent).toBe("first");
    expect(within(row).getByText("cargo test -p ctmux-app")).toBeTruthy();
    expect(row.querySelector(".session-directory")?.textContent).toContain("/apps/desktop");
    expect(row.querySelector("small")?.firstElementChild).toBe(row.querySelector(".session-directory"));
    expect(row.querySelector(".session-status")).toBeNull();
    expect(row.getAttribute("aria-description")).toContain("Last seen running");
  });

  it.each([
    ["cargo test", "cargo test --workspace", "--workspace"],
    ["cargo", "cargo-watch", "cargo-watch"],
  ])("omits only a complete session name %s from the visible command %s", (name, running_command, activity) => {
    const shell = { ...session, name };
    renderHostConnection(undefined, {
      sessions: [shell],
      shellStates: new Map([[sessionKey(shell), { ...shellState, running_command }]]),
    });
    const row = screen.getByRole("button", { name: /apps\/desktop/ });
    const title = within(row.querySelector<HTMLElement>(".session-title")!);
    expect(title.getByText(name)).toBeTruthy();
    expect(title.getByText(activity)).toBeTruthy();
    expect(row.title).toContain(running_command);
  });

  it("shows the foreground program beside the session name without a shell integration", () => {
    renderHostConnection(undefined, {
      sessions: [session],
      shellStates: new Map([[sessionKey(session), {
        ...shellState, shell_type: "unknown", prompt_phase: "unknown", running_command: null,
        foreground_process_name: "nvim",
      }]]),
    });
    const row = screen.getByRole("button", { name: /nvim/ });
    expect(within(row).getByText("nvim")).toBeTruthy();
  });

  it("shows the directory once when it matches the observed command", () => {
    renderHostConnection(undefined, {
      sessions: [session],
      shellStates: new Map([[sessionKey(session), {
        ...shellState,
        cwd_display: "~/desktop",
        running_command: shellState.cwd,
      }]]),
    });
    const row = screen.getByRole("button", { name: "~/desktop — first" });
    expect(row.title).toBe("first\n~/desktop");
    expect(row.querySelector("strong")?.textContent).toBe("first");
    expect(row.textContent?.match(/~\/desktop/g)).toHaveLength(1);
    expect(row.querySelector(".session-activity")).toBeNull();
  });

  it("distinguishes idle sessions in the same working directory", () => {
    const idleState = { ...shellState, cwd_display: "~/desktop", prompt_phase: "at_prompt" } as const;
    renderHostConnection(undefined, {
      sessions: [session, secondSession],
      shellStates: new Map([[sessionKey(session), idleState], [sessionKey(secondSession), idleState]]),
    });
    for (const name of ["first", "second"]) {
      const row = screen.getByRole("button", { name: `~/desktop — zsh — ${name}` });
      expect(row.querySelector("strong")?.textContent).toBe(name);
      expect(row.querySelector(".session-directory")?.textContent).toBe("~/desktop");
    }
  });

  it("uses the saved names to distinguish sessions without shell state", () => {
    renderHostConnection(undefined, { sessions: [session, secondSession] });
    for (const name of ["first", "second"]) {
      const row = screen.getByRole("button", { name: `Shell — ${name}` });
      expect(row.querySelector("strong")?.textContent).toBe(name);
    }
  });

  describe("session actions", () => {
    const trigger = (name: string) => screen.getByRole("button", { name: `Session actions for ${name}` });
    const menu = (name: string) => screen.getByRole("menu", { name: `Session actions for ${name}` });

    it("supports F2 from the session menu and ignores modified, composing or repeated presses on the row", async () => {
      const user = userEvent.setup();
      const props = renderHostConnection(undefined, { sessions: [session] });
      const row = screen.getByRole("button", { name: "Shell — first" });
      row.focus();
      for (const extra of [{ ctrlKey: true }, { altKey: true }, { metaKey: true }, { shiftKey: true },
        { repeat: true }, { isComposing: true }]) {
        expect(fireEvent.keyDown(row, { key: "F2", ...extra })).toBe(true);
      }
      expect(props.can_rename).not.toHaveBeenCalled();
      await user.keyboard("{Shift>}{F10}{/Shift}");
      const rename = within(menu("first")).getByRole("menuitem", { name: "Rename session…" });
      expect(rename.getAttribute("aria-keyshortcuts")).toBe("F2");
      expect(rename.querySelector("kbd")?.textContent).toBe("F2");
      await user.keyboard("{F2}");
      expect(props.on_rename).toHaveBeenCalledExactlyOnceWith(session);
      expect(props.onSelect).not.toHaveBeenCalled();
      expect(screen.queryByRole("menu")).toBeNull();
      expect(document.activeElement).toBe(row);
    });

    it("does not rename busy or ineligible sessions from a focused row", () => {
      const props = renderHostConnection(undefined, {
        sessions: [session], closingTabKeys: new Set([sessionKey(session)]),
      });
      const row = screen.getByRole("button", { name: "Shell — first" });
      row.focus();
      expect(fireEvent.keyDown(row, { key: "F2" })).toBe(true);
      expect(props.can_rename).not.toHaveBeenCalled();
      props.update({ closingTabKeys: new Set(), can_rename: () => false });
      expect(fireEvent.keyDown(row, { key: "F2" })).toBe(true);
      expect(props.on_rename).not.toHaveBeenCalled();
    });

    it("keeps one action button per row and separates termination from closing or removing", async () => {
      const user = userEvent.setup();
      const props = renderHostConnection(undefined, {
        sessions: [session], openTabKeys: new Set([sessionKey(session)]),
      });
      const row = screen.getByRole("button", { name: "Shell — first" });
      const more = trigger("first");
      expect(within(row.closest<HTMLElement>(".session-row")!).getAllByRole("button")).toEqual([row, more]);
      expect(more.getAttribute("aria-haspopup")).toBe("menu");
      expect(more.getAttribute("aria-expanded")).toBe("false");
      await user.click(more);
      expect(more.getAttribute("aria-expanded")).toBe("true");
      const actions = within(menu("first"));
      const close = actions.getByRole("menuitem", { name: "Close tab" });
      const rename = actions.getByRole("menuitem", { name: "Rename session…" });
      const remove = actions.getByRole("menuitem", { name: "Remove from workspace…" });
      const terminate = actions.getByRole("menuitem", { name: "Terminate session…" });
      expect(actions.getAllByRole("menuitem")).toEqual([close, rename, remove, terminate]);
      expect(actions.getByRole("separator").nextElementSibling).toBe(terminate);
      expect(document.activeElement).toBe(close);
      await user.keyboard("{End}");
      expect(document.activeElement).toBe(terminate);
      await user.keyboard("{Escape}");
      expect(screen.queryByRole("menu")).toBeNull();
      expect(document.activeElement).toBe(more);
      expect(more.getAttribute("aria-expanded")).toBe("false");
      expect(props.onRequestClose).not.toHaveBeenCalled();
      expect(props.onDisconnect).not.toHaveBeenCalled();
      expect(props.onForget).not.toHaveBeenCalled();
      expect(props.onSelect).not.toHaveBeenCalled();
      await user.click(row);
      expect(props.onSelect).toHaveBeenCalledExactlyOnceWith(session);
    });

    it("marks open shell and task tabs independently of unseen output and attachment", () => {
      const key = sessionKey(session);
      const task_key = "task:local:task-1";
      const props = renderHostConnection(undefined, {
        sessions: [session, secondSession], selectedSessionKey: sessionKey(secondSession),
        openTabKeys: new Set([key, task_key, sessionKey(secondSession)]),
        unseen_output_keys: new Set([key, task_key]),
        interactiveTasks: [interactiveTask()], onCloseTaskTab: vi.fn(),
      });
      const shell = screen.getByRole("button", { name: "Shell — first" });
      const task = screen.getByRole("button", { name: "Dev server — interactive task" });
      for (const row of [shell, task]) {
        expect(row.closest("[data-tab-open]")).toBeTruthy();
        expect(row.getAttribute("aria-description")).toContain("Tab is open");
        expect(row.getAttribute("aria-description")).toContain("Unseen output");
        expect(row.title).toContain("Middle-click to close the tab");
      }
      props.update({ closingTabKeys: new Set([key, task_key]) });
      for (const row of [shell, task]) expect(row.title).not.toContain("Middle-click");
      props.update({ openTabKeys: new Set([sessionKey(secondSession)]), unseen_output_keys: new Set() });
      for (const row of [shell, task]) {
        expect(row.isConnected).toBe(true);
        expect(row.closest("[data-tab-open]")).toBeNull();
        expect(row.getAttribute("aria-description") ?? "").not.toContain("Tab is open");
        expect(row.title).not.toContain("Middle-click");
      }
    });

    it("pins a background saved tab by host and session without opening a connection", async () => {
      const user = userEvent.setup();
      const remote: SessionSummary = { ...session, target: remoteHost, status: "unknown" };
      const key = sessionKey(remote);
      const props = renderHostConnection(undefined, {
        sessions: [session, remote], selectedSessionKey: sessionKey(session),
        openTabKeys: new Set([sessionKey(session), key]), on_set_tab_pinned: vi.fn(),
      });
      const group = within(screen.getByRole("region", { name: "Build machine sessions" }));
      const row = group.getByRole("button", { name: "Shell — first" });
      row.focus();
      await user.keyboard("{Shift>}{F10}{/Shift}");
      await user.click(within(menu("first")).getByRole("menuitem", { name: "Pin tab" }));
      expect(props.on_set_tab_pinned).toHaveBeenCalledExactlyOnceWith(key, true);
      expect(document.activeElement).toBe(row);
      props.update({ pinned_tab_keys: new Set([key]) });
      expect(row.getAttribute("aria-description")).toContain("Pinned tab");
      expect(row.title).toContain("Pinned tab");
      expect(row.querySelector(".session-pin")?.getAttribute("aria-hidden")).toBe("true");
      expect(document.querySelectorAll(".session-pin")).toHaveLength(1);
      const more = group.getByRole("button", { name: "Session actions for first" });
      await user.click(more);
      await user.click(within(menu("first")).getByRole("menuitem", { name: "Unpin tab" }));
      expect(props.on_set_tab_pinned).toHaveBeenLastCalledWith(key, false);
      expect(document.activeElement).toBe(more);
      expect(props.onSelect).not.toHaveBeenCalled();
      expect(props.onConnectHost).not.toHaveBeenCalled();
      expect(props.onDisconnect).not.toHaveBeenCalled();
    });

    it("uses the task tab key and keeps a tab action ahead of Stop task", async () => {
      const user = userEvent.setup();
      const key = "task:local:task-1";
      const props = renderHostConnection(undefined, {
        interactiveTasks: [interactiveTask()], openTabKeys: new Set([key]),
        pinned_tab_keys: new Set([key]), unseen_output_keys: new Set([key]),
        onSelectTask: vi.fn(), onCloseTaskTab: vi.fn(), onStopTask: vi.fn(), on_set_tab_pinned: vi.fn(),
      });
      const row = screen.getByRole("button", { name: "Dev server — interactive task" });
      expect(row.getAttribute("aria-description")).toContain("Pinned tab");
      expect(row.getAttribute("aria-description")).toContain("Unseen output");
      expect(row.querySelector(".session-pin")).toBeTruthy();
      expect(row.querySelector(".session-unseen")).toBeTruthy();
      fireEvent.contextMenu(row);
      expect(document.activeElement).toBe(screen.getByRole("menuitem", { name: "Close tab" }));
      await user.keyboard("{ArrowDown}");
      expect(document.activeElement).toBe(screen.getByRole("menuitem", { name: "Unpin tab" }));
      await user.keyboard("{Enter}");
      expect(props.on_set_tab_pinned).toHaveBeenCalledExactlyOnceWith(key, false);
      expect(document.activeElement).toBe(row);
      props.update({ pinned_tab_keys: new Set(), onCloseTaskTab: undefined });
      fireEvent.contextMenu(row);
      expect(document.activeElement).toBe(screen.getByRole("menuitem", { name: "Pin tab" }));
      await user.keyboard("{Enter}");
      expect(props.on_set_tab_pinned).toHaveBeenLastCalledWith(key, true);
      expect(props.onStopTask).not.toHaveBeenCalled();
      expect(props.onSelectTask).not.toHaveBeenCalled();
      expect(props.onCloseTaskTab).not.toHaveBeenCalled();
    });

    it("drops stale pins on closed tabs and dismisses the menu when closing starts", () => {
      const keys = new Set([sessionKey(session), "task:local:task-1"]);
      const props = renderHostConnection(undefined, {
        sessions: [session], interactiveTasks: [interactiveTask()], pinned_tab_keys: keys,
        onSelectTask: vi.fn(), onCloseTaskTab: vi.fn(), on_set_tab_pinned: vi.fn(),
      });
      for (const name of ["Shell — first", "Dev server — interactive task"]) {
        props.update({});
        const row = screen.getByRole("button", { name });
        expect(row.querySelector(".session-pin")).toBeNull();
        expect(row.getAttribute("aria-description") ?? "").not.toContain("Pinned tab");
        fireEvent.contextMenu(row);
        expect(screen.getByRole("menuitem", { name: "Open tab" })).toBeTruthy();
        expect(screen.queryByRole("menuitem", { name: /pin tab/i })).toBeNull();
        fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
        props.update({ openTabKeys: keys });
        fireEvent.contextMenu(row);
        expect(screen.getByRole("menuitem", { name: "Unpin tab" })).toBeTruthy();
        props.update({ openTabKeys: keys, closingTabKeys: keys });
        expect(screen.queryByRole("menu")).toBeNull();
      }
      expect(props.on_set_tab_pinned).not.toHaveBeenCalled();
    });

    it("only closes an available tab on a completed middle click on its row", () => {
      const key = sessionKey(session);
      const task_key = "task:local:task-1";
      const props = renderHostConnection(undefined, {
        sessions: [session], selectedSessionKey: key, openTabKeys: new Set([key, task_key]),
        interactiveTasks: [interactiveTask()], onSelectTask: vi.fn(), onCloseTaskTab: vi.fn(), onStopTask: vi.fn(),
      });
      const shell = screen.getByRole("button", { name: "Shell — first" });
      const task = screen.getByRole("button", { name: "Dev server — interactive task" });
      const aux = (row: HTMLElement, button = 1) =>
        fireEvent(row, new MouseEvent("auxclick", { button, bubbles: true, cancelable: true }));
      for (const row of [shell, task]) {
        expect(fireEvent.mouseDown(row, { button: 1 })).toBe(false);
        aux(row, 2);
      }
      for (const button of [trigger("first"), screen.getByRole("button", { name: "Task actions for Dev server" })]) {
        expect(fireEvent.mouseDown(button, { button: 1 })).toBe(false);
        aux(button);
      }
      props.update({ closingTabKeys: new Set([key, task_key]) });
      aux(shell);
      aux(task);
      fireEvent.click(shell);
      fireEvent.click(task);
      expect(screen.getByRole("button", { name: "Task actions for Dev server" })).toHaveProperty("disabled", true);
      props.update({ onCloseTaskTab: undefined });
      aux(task);
      props.update({ closingSessionKeys: new Set([key]) });
      aux(shell);
      props.update({ openTabKeys: new Set() });
      for (const row of [shell, task]) {
        expect(fireEvent.mouseDown(row, { button: 1 })).toBe(false);
        aux(row);
      }
      expect(props.onDisconnect).not.toHaveBeenCalled();
      expect(props.onCloseTaskTab).not.toHaveBeenCalled();
      props.update({});
      aux(shell);
      aux(task);
      expect(props.onDisconnect).toHaveBeenCalledExactlyOnceWith(session);
      expect(props.onCloseTaskTab).toHaveBeenCalledExactlyOnceWith(task_key);
      expect(props.onSelect).not.toHaveBeenCalled();
      expect(props.onSelectTask).not.toHaveBeenCalled();
      expect(props.onStopTask).not.toHaveBeenCalled();
      expect(props.onRequestClose).not.toHaveBeenCalled();
      expect(props.onForget).not.toHaveBeenCalled();
    });

    it.each([
      { paused: true, missing: false, alternate: true, hint: "View saved session offline" },
      { paused: false, missing: true, alternate: false, hint: "View saved session offline" },
      { paused: false, missing: true, alternate: true, hint: "Connect to this session" },
      { paused: false, missing: false, alternate: false, hint: "Connect to this session" },
    ])("explains Open tab for paused=$paused, unavailable=$missing and alternate=$alternate", ({ paused, missing, alternate, hint }) => {
      const target = { ...remoteHost, ...(missing && { unavailable: "Missing route" }) };
      const remote = { ...session, target };
      const props = renderHostConnection({
        state: "disconnected", manually_disconnected: paused, method_names: [], message: null,
      }, {
        sessions: [remote], targets: [target],
        connectableHostKeys: new Set(alternate ? [targetKey(target)] : []),
      });
      fireEvent.click(trigger("first"));
      const open = within(menu("first")).getByRole("menuitem", { name: "Open tab" });
      expect(open.getAttribute("aria-description")).toBe(hint);
      expect(open.textContent).toContain(hint);
      for (const name of ["Rename session…", "Terminate session…"]) {
        const action = within(menu("first")).getByRole("menuitem", { name });
        expect(action).toHaveProperty("disabled", paused || missing);
        if (paused || missing) expect(action.getAttribute("aria-description")).toBe("Connect host first");
      }
      expect(within(menu("first")).getByRole("menuitem", { name: "Remove from workspace…" }))
        .toHaveProperty("disabled", false);
      fireEvent.click(open);
      expect(props.onSelect).toHaveBeenCalledExactlyOnceWith(remote);
      expect(props.onConnectHost).not.toHaveBeenCalled();
    });

    it("offers Close tab for inactive tabs and Open tab for listed sessions", async () => {
      const user = userEvent.setup();
      const props = renderHostConnection(undefined, {
        sessions: [session, secondSession, listedOnlySession],
        selectedSessionKey: sessionKey(session),
        openTabKeys: new Set([sessionKey(session), sessionKey(secondSession)]),
      });
      await user.click(trigger("second"));
      expect(within(menu("second")).queryByRole("menuitem", { name: "Open tab" })).toBeNull();
      await user.click(within(menu("second")).getByRole("menuitem", { name: "Close tab" }));
      expect(props.onDisconnect).toHaveBeenCalledExactlyOnceWith(secondSession);
      const row = screen.getByRole("button", { name: "Shell — second" });
      expect(document.activeElement).toBe(row);
      props.update({ closingTabKeys: new Set([sessionKey(secondSession)]) });
      expect(document.activeElement).toBe(row);
      await user.keyboard("{Enter}");
      expect(props.onSelect).not.toHaveBeenCalled();
      props.update({ openTabKeys: new Set([sessionKey(session)]) });
      expect(document.activeElement).toBe(row);
      await user.click(trigger("listed-only"));
      expect(within(menu("listed-only")).queryByRole("menuitem", { name: "Close tab" })).toBeNull();
      await user.click(within(menu("listed-only")).getByRole("menuitem", { name: "Open tab" }));
      expect(props.onSelect).toHaveBeenCalledExactlyOnceWith(listedOnlySession);
      expect(props.onRequestClose).not.toHaveBeenCalled();
      expect(props.onForget).not.toHaveBeenCalled();
    });

    it.each([
      ["ArrowUp", "first"], ["ArrowDown", "listed-only"],
      ["PageUp", "first"], ["PageDown", "listed-only"],
    ])("moves from a closing tab's row with %s and skips other busy rows", async (key, destination) => {
      const user = userEvent.setup();
      const busy = { ...session, session_id: "busy", name: "busy" };
      const props = renderHostConnection(undefined, {
        sessions: [session, secondSession, busy, listedOnlySession],
        openTabKeys: new Set([sessionKey(session), sessionKey(secondSession), sessionKey(busy)]),
        selectedSessionKey: sessionKey(session),
      });
      await user.click(trigger("second"));
      await user.click(within(menu("second")).getByRole("menuitem", { name: "Close tab" }));
      props.update({ closingTabKeys: new Set([sessionKey(secondSession), sessionKey(busy)]) });
      expect(document.activeElement).toBe(screen.getByRole("button", { name: "Shell — second" }));
      await user.keyboard(`{${key}}`);
      expect(document.activeElement).toBe(screen.getByRole("button", { name: `Shell — ${destination}` }));
      expect(props.onDisconnect).toHaveBeenCalledExactlyOnceWith(secondSession);
      expect(props.onSelect).not.toHaveBeenCalled();
    });

    it("targets the right-clicked session even when another host has the same name and ID", async () => {
      const user = userEvent.setup();
      const remote = { ...session, target: remoteHost };
      const props = renderHostConnection(undefined, {
        sessions: [session, remote], selectedSessionKey: sessionKey(session),
        openTabKeys: new Set([sessionKey(session)]),
      });
      const group = within(screen.getByRole("region", { name: "Build machine sessions" }));
      const row = group.getByRole("button", { name: "Shell — first" });
      const more = group.getByRole("button", { name: "Session actions for first" });
      expect(fireEvent.contextMenu(row.querySelector("strong")!)).toBe(false);
      await user.click(within(menu("first")).getByRole("menuitem", { name: "Remove from workspace…" }));
      expect(props.onForget).toHaveBeenCalledExactlyOnceWith(remote);
      expect(fireEvent.contextMenu(more)).toBe(false);
      await user.click(within(menu("first")).getByRole("menuitem", { name: "Terminate session…" }));
      expect(props.onRequestClose).toHaveBeenCalledExactlyOnceWith(remote);
      expect(props.onSelect).not.toHaveBeenCalled();
      expect(props.onConnectHost).not.toHaveBeenCalled();
      expect(props.onDisconnect).not.toHaveBeenCalled();
    });

    it.each(["{Shift>}{F10}{/Shift}", "{ContextMenu}"])("opens from the row with %s and returns focus on Escape", async (key) => {
      const user = userEvent.setup();
      const props = renderHostConnection(undefined, { sessions: [session, secondSession] });
      const row = screen.getByRole("button", { name: "Shell — second" });
      row.focus();
      await user.keyboard(key);
      expect(document.activeElement).toBe(within(menu("second")).getByRole("menuitem", { name: "Open tab" }));
      await user.keyboard("{ArrowDown}");
      expect(document.activeElement).toBe(within(menu("second")).getByRole("menuitem", { name: "Rename session…" }));
      await user.keyboard("{ArrowDown}");
      expect(document.activeElement).toBe(within(menu("second")).getByRole("menuitem", { name: "Move up" }));
      await user.keyboard("{ArrowDown}");
      expect(document.activeElement).toBe(within(menu("second")).getByRole("menuitem", { name: "Remove from workspace…" }));
      await user.keyboard("{Escape}");
      expect(document.activeElement).toBe(row);
      expect(screen.queryByRole("menu")).toBeNull();
      expect(props.onSelect).not.toHaveBeenCalled();
      expect(props.onForget).not.toHaveBeenCalled();
    });

    it("continues tab navigation from the row after leaving the action menu", async () => {
      const user = userEvent.setup();
      const props = renderHostConnection(undefined, { sessions: [session, secondSession] });
      await user.click(trigger("first"));
      await user.tab();
      expect(screen.queryByRole("menu")).toBeNull();
      expect(document.activeElement).toBe(screen.getByRole("button", { name: "Shell — second" }));
      await user.click(trigger("first"));
      await user.tab({ shift: true });
      expect(screen.queryByRole("menu")).toBeNull();
      expect(document.activeElement).toBe(trigger("first"));
      expect(props.onSelect).not.toHaveBeenCalled();
    });

    it("places a tall menu beside the session when it would cover the row", () => {
      vi.stubGlobal("innerWidth", 760);
      vi.stubGlobal("innerHeight", 520);
      renderHostConnection(undefined, { sessions: [session] });
      const row = screen.getByRole("button", { name: "Shell — first" });
      row.closest<HTMLElement>(".session-row")!.getBoundingClientRect = () => new DOMRect(8, 224, 230, 46);
      const width = vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(230);
      const height = vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(280);
      try {
        fireEvent.contextMenu(row);
        expect(menu("first").style.left).toContain("242px");
        expect(menu("first").style.top).toContain("107px");
      } finally {
        width.mockRestore();
        height.mockRestore();
      }
    });

    it("keeps a menu open for the scroll that revealed its row and closes it when the row moves", () => {
      renderHostConnection(undefined, { sessions: [session] });
      const list = document.querySelector<HTMLElement>(".session-list")!;
      const row = screen.getByRole("button", { name: "Shell — first" });
      row.closest<HTMLElement>(".session-row")!.getBoundingClientRect =
        () => new DOMRect(8, 380 - list.scrollTop, 240, 46);
      list.scrollTop = 220;
      fireEvent.keyDown(row, { key: "F10", shiftKey: true });
      const first = within(menu("first")).getAllByRole("menuitem")[0];
      fireEvent.scroll(list);
      expect(document.activeElement).toBe(first);
      fireEvent.scroll(menu("first"));
      expect(document.activeElement).toBe(first);
      list.scrollTop += 30;
      fireEvent.scroll(list);
      expect(screen.queryByRole("menu")).toBeNull();
      expect(document.activeElement).toBe(row);
      expect(list.scrollTop).toBe(250);
    });

    it("dismisses a menu when its row becomes busy or is hidden", () => {
      const props = renderHostConnection(undefined, { sessions: [session] });
      fireEvent.contextMenu(screen.getByRole("button", { name: "Shell — first" }));
      expect(menu("first")).toBeTruthy();
      props.update({ closingTabKeys: new Set([sessionKey(session)]) });
      expect(screen.queryByRole("menu")).toBeNull();
      props.update({ closingTabKeys: new Set() });
      fireEvent.click(trigger("first"));
      fireEvent.click(screen.getByRole("button", { name: "Collapse local" }));
      expect(screen.queryByRole("menu")).toBeNull();
      expect(props.onSelect).not.toHaveBeenCalled();
    });

    it("blocks row actions while a tab is disconnecting or its session is terminating", () => {
      renderHostConnection(undefined, {
        sessions: [session, secondSession],
        openTabKeys: new Set([sessionKey(session), sessionKey(secondSession)]),
        closingTabKeys: new Set([sessionKey(session)]),
        closingSessionKeys: new Set([sessionKey(secondSession)]),
      });
      expect(screen.getByRole("button", { name: "Shell — first" }).textContent).toContain("Closing tab…");
      expect(screen.getByRole("button", { name: "Shell — second" }).textContent).toContain("Terminating…");
      for (const name of ["first", "second"]) {
        expect(trigger(name)).toHaveProperty("disabled", true);
        fireEvent.contextMenu(screen.getByRole("button", { name: `Shell — ${name}` }));
        expect(screen.queryByRole("menu")).toBeNull();
      }
    });
  });

  it("keeps empty hosts actionable and supports keyboard disclosure without disconnecting sessions", async () => {
    const user = userEvent.setup();
    const remote: ConnectionTarget = {
      kind: "ssh",
      destination: "build-host",
      remote_info: { remote_id: "remote-1", agent_version: "0.1.0" },
    };
    const onNewShell = vi.fn();
    const onConnectHost = vi.fn();
    const onPortForward = vi.fn();
    const onDisconnect = vi.fn();
    const onAddHost = vi.fn();
    const onHostSettings = vi.fn();
    render(
      <SessionSidebar
        targets={[session.target, remote]}
        targetErrors={new Map()}
        sessions={[session]}
        shellStates={new Map()}
        selectedSessionKey={sessionKey(session)}
        openTabKeys={new Set([sessionKey(session)])}
        loading={false}
        creating={false}
        closingSessionKeys={new Set()}
        closingTabKeys={new Set()}
        onRefresh={vi.fn()}
        onSelect={vi.fn()}
        onNewShell={onNewShell}
        onDisconnect={onDisconnect}
        onRequestClose={vi.fn()}
        onAddHost={onAddHost}
        onHostSettings={onHostSettings}
        onConnectHost={onConnectHost}
        onPortForward={onPortForward}
        onAddExisting={vi.fn()}
        onForget={vi.fn()}
        can_rename={() => true}
        on_rename={vi.fn()}
      />,
    );

    const localGroup = screen.getByRole("button", { name: "Collapse local" });
    localGroup.focus();
    await user.keyboard("{Enter}");
    expect(localGroup.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByRole("button", { name: "Shell — first" })).toBeNull();
    expect(onDisconnect).not.toHaveBeenCalled();

    await user.keyboard(" ");
    expect(localGroup.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByRole("button", { name: "Shell — first" })).toBeTruthy();
    expect(screen.queryByText("No known sessions")).toBeNull();
    expect(screen.queryByRole("button", { name: "Expand build-host" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Collapse build-host" })).toBeNull();
    const actions = openHostActions("build-host");
    expect(actions.queryByRole("menuitem", { name: "Remove build-host" })).toBeNull();
    const connect = actions.getByRole("menuitem", { name: "Connect to build-host" });
    expect(connect.title).toContain("Agent 0.1.0\nRemote ID: remote-1");
    await user.click(connect);
    await user.click(openHostActions("build-host").getByRole("menuitem", { name: "Port forwarding for build-host" }));
    expect(screen.queryByRole("button", { name: "Remove build-host" })).toBeNull();
    expect(onConnectHost).toHaveBeenCalledWith(remote);
    expect(onPortForward).toHaveBeenCalledWith(remote);
    await user.click(screen.getByRole("button", { name: "New shell on build-host" }));
    expect(onNewShell).toHaveBeenLastCalledWith(remote);
    await user.click(screen.getByRole("button", { name: "New shell on local" }));
    expect(onNewShell).toHaveBeenLastCalledWith(session.target);

    await user.click(openHostActions("build-host").getByRole("menuitem", { name: "Host settings for build-host" }));
    expect(onHostSettings).toHaveBeenCalledWith(remote);
    const heading = openHeadingActions();
    expect(heading.queryByRole("menuitem", { name: "Add host with gateways" })).toBeNull();
    await user.click(heading.getByRole("menuitem", { name: "Add host" }));
    expect(onAddHost).toHaveBeenCalledOnce();
    expect(screen.queryByRole("menu")).toBeNull();
  });

  function interactiveTask(): ManagedTask {
    return {
      task_id: "task-1",
      definition: {
        name: "Dev server",
        program: "cargo",
        arguments: ["run"],
        working_directory: null,
        execution_mode: "interactive",
      },
      desired_state: "running",
      active_run: {
        run_id: "run-1",
        state: "running",
        started_at_ms: 1,
        ended_at_ms: null,
        exit_code: null,
        interactive: {
          session_id: "task-session",
          instance_id: "ctmux-1",
          ctmux_socket: "/tmp/ctmux.sock",
          released: false,
        },
      },
      last_run: null,
    };
  }

  it("returns from browsing on Escape after closing menus and filters, without activating rows", async () => {
    const user = userEvent.setup();
    const leave = vi.fn();
    const props = renderHostConnection(undefined, {
      sessions: [session, secondSession], selectedSessionKey: sessionKey(session), on_return_to_tab: leave,
      interactiveTasks: [interactiveTask()], onSelectTask: vi.fn(),
    });
    const row = screen.getByRole("button", { name: "Shell — second" });
    row.focus();
    for (const key of ["isComposing", "repeat", "ctrlKey", "metaKey", "altKey", "shiftKey"]) {
      expect(fireEvent.keyDown(row, { key: "Escape", [key]: true })).toBe(true);
    }
    await user.keyboard("{Shift>}{F10}{/Shift}{Escape}");
    expect(document.activeElement).toBe(row);
    await user.keyboard("/");
    expect(screen.getByRole("searchbox")).toBe(document.activeElement);
    await user.keyboard("{ArrowDown}{Escape}");
    expect(screen.queryByRole("searchbox")).toBeNull();
    expect(leave).not.toHaveBeenCalled();
    const trigger = screen.getByRole("button", { name: "Task actions for Dev server" });
    const new_shell = screen.getByRole("button", { name: "New shell on Build machine" });
    for (const target of [row, trigger, new_shell]) {
      target.focus();
      expect(fireEvent.keyDown(target, { key: "Escape" })).toBe(false);
    }
    expect(leave).toHaveBeenCalledTimes(3);
    expect(props.onSelect).not.toHaveBeenCalled();
    expect(props.onSelectTask).not.toHaveBeenCalled();
    expect(props.onConnectHost).not.toHaveBeenCalled();
  });

  it("opens the task menu without selecting the task and keeps Stop separate from tab actions", async () => {
    const user = userEvent.setup();
    const task = interactiveTask();
    const key = "task:local:task-1";
    const props = renderHostConnection(undefined, {
      interactiveTasks: [task], openTabKeys: new Set([key]),
      onSelectTask: vi.fn(), onCloseTaskTab: vi.fn(), onStopTask: vi.fn(),
    });
    const row = screen.getByRole("button", { name: "Dev server — interactive task" });
    const trigger = screen.getByRole("button", { name: "Task actions for Dev server" });
    expect(row.closest(".session-row")?.querySelectorAll(".session-action")).toHaveLength(1);
    expect(screen.queryByRole("button", { name: "Stop Dev server" })).toBeNull();
    row.focus();
    await user.keyboard("{Shift>}{F10}{/Shift}");
    const close = screen.getByRole("menuitem", { name: "Close tab" });
    expect(document.activeElement).toBe(close);
    expect(close.textContent).toContain("Doesn’t stop the task");
    expect(screen.getByRole("menuitem", { name: "Stop task" }).hasAttribute("data-danger")).toBe(true);
    await user.keyboard("{Escape}");
    expect(document.activeElement).toBe(row);
    expect(props.onSelectTask).not.toHaveBeenCalled();
    fireEvent.contextMenu(row);
    await user.keyboard("{Enter}");
    expect(props.onCloseTaskTab).toHaveBeenCalledExactlyOnceWith(key);
    expect(document.activeElement).toBe(row);
    props.update({ openTabKeys: new Set() });
    await user.click(trigger);
    expect(document.activeElement).toBe(screen.getByRole("menuitem", { name: "Open tab" }));
    await user.keyboard("{Enter}");
    expect(props.onSelectTask).toHaveBeenCalledExactlyOnceWith(task);
    expect(props.onStopTask).not.toHaveBeenCalled();
    expect(props.onRequestClose).not.toHaveBeenCalled();
    expect(props.onDisconnect).not.toHaveBeenCalled();
  });

  it("lets a closing task row start paging but skips it as a Home or arrow destination", async () => {
    const user = userEvent.setup();
    const key = "task:local:task-1";
    const props = renderHostConnection(undefined, {
      interactiveTasks: [interactiveTask()], sessions: [session], openTabKeys: new Set([key]),
      onSelectTask: vi.fn(), onCloseTaskTab: vi.fn(),
    });
    const task = screen.getByRole("button", { name: "Dev server — interactive task" });
    const shell = screen.getByRole("button", { name: "Shell — first" });
    task.focus();
    await user.keyboard("{Shift>}{F10}{/Shift}{Enter}");
    props.update({ closingTabKeys: new Set([key]) });
    expect(document.activeElement).toBe(task);
    await user.keyboard("{Enter}{PageDown}");
    expect(document.activeElement).toBe(shell);
    await user.keyboard("{ArrowUp}");
    expect(document.activeElement).toBe(shell);
    task.focus();
    await user.keyboard("{Home}");
    expect(document.activeElement).toBe(shell);
    expect(props.onCloseTaskTab).toHaveBeenCalledExactlyOnceWith(key);
    expect(props.onSelectTask).not.toHaveBeenCalled();
    expect(props.onSelect).not.toHaveBeenCalled();
  });

  it("dismisses the old Stop action on a replacement run and disables it during a task mutation", async () => {
    const user = userEvent.setup();
    const task = interactiveTask();
    const props = renderHostConnection(undefined, {
      interactiveTasks: [task], onSelectTask: vi.fn(), onStopTask: vi.fn(),
    });
    const trigger = () => screen.getByRole("button", { name: "Task actions for Dev server" });
    await user.click(trigger());
    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(screen.getByRole("menuitem", { name: "Stop task" }));
    const replacement = { ...task, active_run: { ...task.active_run!, run_id: "next-run" } };
    props.update({ interactiveTasks: [replacement], onStopTask: undefined });
    await Promise.resolve();
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Dev server — interactive task" }));
    expect(props.onStopTask).not.toHaveBeenCalled();
    await user.click(trigger());
    expect(screen.getByRole("menuitem", { name: "Stop task" }).hasAttribute("disabled")).toBe(true);
    await user.keyboard("{Escape}");
    expect(document.activeElement).toBe(trigger());
  });

  it("moves from a stopped task to the next available row without activating it", async () => {
    const user = userEvent.setup();
    const task = interactiveTask();
    const props = renderHostConnection(undefined, {
      interactiveTasks: [task], sessions: [session, secondSession], closingSessionKeys: new Set([sessionKey(session)]),
      onSelectTask: vi.fn(), onStopTask: vi.fn(),
    });
    const trigger = screen.getByRole("button", { name: "Task actions for Dev server" });
    await user.click(trigger);
    await user.click(screen.getByRole("menuitem", { name: "Stop task" }));
    expect(document.activeElement).toBe(trigger);
    expect(props.onStopTask).toHaveBeenCalledExactlyOnceWith(task);
    props.update({ interactiveTasks: [] });
    await Promise.resolve();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Shell — second" }));
    expect(props.onSelect).not.toHaveBeenCalled();
    expect(props.onSelectTask).not.toHaveBeenCalled();
  });

  it("keeps keyboard focus on a surviving row or the sidebar when the list empties", async () => {
    const props = renderHostConnection(undefined, { sessions: [session, secondSession] });
    screen.getByRole("button", { name: "Shell — second" }).focus();
    props.update({ sessions: [session] });
    await Promise.resolve();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Shell — first" }));
    props.update({ sessions: [] });
    await Promise.resolve();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "New shell" }));
    expect(props.onNewShell).not.toHaveBeenCalled();
  });

  it("returns to the filter if the focused row was the last match", async () => {
    const props = renderHostConnection(undefined, {
      sessions: [session], interactiveTasks: [interactiveTask()], onSelectTask: vi.fn(),
    });
    const { user, filter } = await openFilter();
    await user.type(filter, "Dev server");
    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Dev server — interactive task" }));
    props.update({ interactiveTasks: [] });
    await Promise.resolve();
    expect(document.activeElement).toBe(filter);
    expect(filter.value).toBe("Dev server");
    expect(props.onSelect).not.toHaveBeenCalled();
  });

  it("preserves a newer focus choice when a background task finishes", async () => {
    const props = renderHostConnection(undefined, {
      sessions: [session], interactiveTasks: [interactiveTask()], onSelectTask: vi.fn(),
    });
    screen.getByRole("button", { name: "Dev server — interactive task" }).focus();
    props.update({ interactiveTasks: [] });
    const newer = screen.getByRole("button", { name: "New shell" });
    newer.focus();
    await Promise.resolve();
    expect(document.activeElement).toBe(newer);
    expect(props.onSelect).not.toHaveBeenCalled();
  });

  it("groups ordinary sessions by host and lists active interactive tasks separately", () => {
    const remote = { kind: "ssh" as const, destination: "build-host" };
    const remoteSession = { ...secondSession, target: remote };
    const taskSession = { ...listedOnlySession, session_id: "task-session" };
    const markup = renderToStaticMarkup(
      <SessionSidebar
        targets={[session.target, remote]}
        targetErrors={new Map()}
        sessions={[session, remoteSession, taskSession]}
        interactiveTasks={[interactiveTask()]}
        shellStates={new Map()}
        selectedSessionKey="task:local:task-1"
        openTabKeys={new Set()}
        loading={false}
        creating={false}
        closingSessionKeys={new Set()}
        closingTabKeys={new Set()}
        onRefresh={vi.fn()}
        onSelect={vi.fn()}
        onNewShell={vi.fn()}
        onDisconnect={vi.fn()}
        onRequestClose={vi.fn()}
        onAddHost={vi.fn()}
        onConnectHost={vi.fn()}
        onAddExisting={vi.fn()}
        onForget={vi.fn()}
        can_rename={() => true}
        on_rename={vi.fn()}
        onSelectTask={vi.fn()}
        onStopTask={vi.fn()}
      />,
    );

    expect(markup).toContain('id="session-group-tasks"');
    expect(markup).toContain("Dev server");
    expect(markup).toContain('aria-label="local sessions"');
    expect(markup).toContain('aria-label="build-host sessions"');
    expect(markup).not.toContain("Shell — listed-only");
    expect(markup.indexOf("session-group-tasks")).toBeLessThan(
      markup.indexOf('aria-label="local sessions"'),
    );
  });
});
