// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import { CommandDispatcher } from "../../features/commands/CommandDispatcher";
import type { CommandArguments } from "../../features/commands/types";
import { sessionKey } from "../../features/targets/targets";
import type { SessionSummary, ShellStateSummary, WorkspaceHost } from "../../lib/types";
import { EmptyWorkspace } from "./EmptyWorkspace";

afterEach(cleanup);

const local: SessionSummary = {
  target: { kind: "local" }, session_id: "shell-1", name: "build", status: "unknown",
  terminal_size: { columns: 80, rows: 24, pixel_width: null, pixel_height: null }, next_sequence: "0",
};
const remote: SessionSummary = {
  ...local, target: { kind: "ssh", host_id: "dev", destination: "dev-box" }, last_seen_at_ms: 1000,
};
const host: WorkspaceHost = {
  host_id: "dev", name: "Development", connection_methods: [], preferred_method_id: null,
};
const shell: ShellStateSummary = {
  cwd: "/workspace/app", cwd_display: "~/app", shell_type: "unknown", prompt_phase: "unknown",
  running_command: null, tui_hint: "unknown", observed_sequence: "0", revision: "0",
};

function setup(sessions: SessionSummary[] = [], enabled: (id: string, args: CommandArguments) => boolean = () => true) {
  const dispatcher = new CommandDispatcher();
  const run = vi.fn();
  dispatcher.update([
    COMMAND_IDS.newShell, COMMAND_IDS.addExistingSession, COMMAND_IDS.selectSession,
    COMMAND_IDS.showArchives, COMMAND_IDS.reopenClosedTab,
  ].map((id) => ({
    id, title: id, category: "", enabled: true, isEnabled: (args) => enabled(id, args), run: (args) => run(id, args),
  })), true, (failure) => { throw failure; });
  return { props: {
    sessions, hosts: [host], connectable_host_keys: new Set(["host:dev"]),
    shell_states: new Map([[sessionKey(remote), shell]]), dispatcher,
  }, run };
}

const client = { ...remote, session_id: "client", name: "Client build" };
const logs = { ...remote, session_id: "logs", name: "Logs" };
const localClient = { ...client, target: local.target };
const remembered = [local, remote, client, logs, localClient];
const recently_closed = [
  { kind: "ssh", tab_key: sessionKey(remote), name: remote.name, host: host.name, pinned: false, directory: shell.cwd_display },
  { kind: "task", tab_key: "task:local:tests", name: "Tests", host: "Local", pinned: true },
] as const;

function renderSearch() {
  const { props, run } = setup(remembered, (_, args) => args.session_key !== sessionKey(remote));
  for (const session of [client, logs, localClient]) {
    props.shell_states.set(sessionKey(session), { ...shell, cwd_display: "~/Projects/client" });
  }
  render(<EmptyWorkspace {...props} />);
  return {
    run, user: userEvent.setup(),
    search: screen.getByRole<HTMLInputElement>("searchbox"),
    list: () => within(screen.getByRole("list", { name: "Remembered sessions" })),
  };
}

describe("EmptyWorkspace", () => {
  it("leads with recent tabs beside the session tree and reopens only the chosen task", async () => {
    const user = userEvent.setup();
    const { props, run } = setup(remembered);
    render(<EmptyWorkspace {...props} sessions_visible recently_closed={recently_closed} reopen_shortcut="Alt+T" />);
    const recent = within(screen.getByRole("list", { name: "Recently closed" }));
    const [first, last] = recent.getAllByRole("button");
    expect(first.getAttribute("aria-label")).toContain("build Development ~/app");
    expect(first.querySelector("kbd")?.textContent).toBe("Alt+T");
    expect(last.querySelector("kbd")).toBeNull();
    expect(last.getAttribute("aria-description")).toMatch(/pinned/i);
    expect(screen.queryByRole("searchbox")).toBeNull();
    first.focus();
    await user.keyboard("{End}");
    expect(document.activeElement).toBe(last);
    expect(run).not.toHaveBeenCalled();
    await user.keyboard("{Enter}");
    expect(run).toHaveBeenCalledExactlyOnceWith(COMMAND_IDS.reopenClosedTab, { tab_key: recently_closed[1].tab_key });
  });

  it("leads with remembered sessions when the tree is hidden and keeps the two lists independent", async () => {
    const user = userEvent.setup();
    const { props, run } = setup(remembered, (_, args) => args.tab_key !== recently_closed[1].tab_key);
    render(<EmptyWorkspace {...props} recently_closed={recently_closed} sessions_visible={false} />);
    await user.type(screen.getByRole("searchbox"), "logs");
    expect(screen.getByText("1 of 5")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: /Recently closed/, pressed: false }));
    const recent = within(screen.getByRole("list", { name: "Recently closed" }));
    expect(recent.getAllByRole("button")).toHaveLength(2);
    const disabled = recent.getByRole<HTMLButtonElement>("button", { name: /Tests/ });
    expect(disabled.disabled).toBe(true);
    await user.click(disabled);
    await user.click(screen.getByRole("button", { name: /Remembered sessions/, pressed: false }));
    expect(screen.getByRole<HTMLInputElement>("searchbox").value).toBe("logs");
    await user.click(within(screen.getByRole("list")).getByRole("button", { name: /Logs/ }));
    expect(run).toHaveBeenCalledExactlyOnceWith(COMMAND_IDS.selectSession, { session_key: sessionKey(logs) });
  });

  it("keeps recovery actions in place when a modal temporarily blocks both commands", () => {
    const { props, run } = setup();
    const tab = { kind: "local" as const, tab_key: sessionKey(local), name: "Build", host: "Local", pinned: true };
    render(<EmptyWorkspace {...props} recently_closed={[tab]} reopen_shortcut="Alt+F2" />);
    const reopen = screen.getByRole<HTMLButtonElement>("button", { name: /Reopen Closed Tab.*Build.*Local/ });
    const archives = screen.getByRole<HTMLButtonElement>("button", { name: "Archived sessions" });
    expect(reopen.querySelector("kbd")?.textContent).toBe("Alt+F2");
    const token = Symbol();
    act(() => props.dispatcher.setScope(token, { commands: [] }));
    expect(reopen.disabled).toBe(true);
    expect(archives.disabled).toBe(true);
    act(() => props.dispatcher.removeScope(token));
    fireEvent.click(archives);
    fireEvent.click(reopen);
    expect(run.mock.calls).toEqual([[COMMAND_IDS.showArchives, {}], [COMMAND_IDS.reopenClosedTab, { tab_key: tab.tab_key }]]);
  });

  it("keeps four eligible sessions visible without search even when other sessions have ended", () => {
    const { props } = setup([...remembered.slice(0, 4), { ...localClient, status: "exited" }]);
    render(<EmptyWorkspace {...props} />);
    expect(screen.queryByRole("searchbox")).toBeNull();
    expect(within(screen.getByRole("list")).getAllByRole("button")).toHaveLength(4);
  });

  it("browses a short remembered list without a filter until a session is activated", async () => {
    const user = userEvent.setup();
    const { props, run } = setup([local, remote, client], (_, args) => args.session_key !== sessionKey(remote));
    render(<EmptyWorkspace {...props} />);
    const [first, , last] = within(screen.getByRole("list")).getAllByRole("button");
    first.focus();
    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(last);
    await user.keyboard("{Home}");
    expect(document.activeElement).toBe(first);
    expect(run).not.toHaveBeenCalled();
    await user.keyboard("{End}");
    expect(document.activeElement).toBe(last);
    await user.keyboard(" ");
    expect(run).toHaveBeenCalledExactlyOnceWith(COMMAND_IDS.selectSession, { session_key: sessionKey(client) });
  });

  it("combines session, host and displayed folder terms and opens only the clicked match", async () => {
    const { run, user, search, list } = renderSearch();
    await user.type(search, "BUILD dEVElop PROjects{Enter}");
    expect(list().getAllByRole("button")).toHaveLength(1);
    const row = list().getByRole("button", { name: "Client build Development ~/Projects/client" });
    expect(within(row).getByTitle("Client build").querySelector("mark")?.textContent).toBe("build");
    expect(within(row).getByTitle("Development").querySelector("mark")?.textContent).toBe("Develop");
    const folder = within(row).getByTitle("~/Projects/client");
    expect(folder.textContent).toBe("~/Projects/client");
    expect(folder.querySelector("mark")?.textContent).toBe("Projects");
    expect(run).not.toHaveBeenCalled();
    await user.click(row);
    expect(run).toHaveBeenCalledExactlyOnceWith(COMMAND_IDS.selectSession, { session_key: sessionKey(client) });
  });

  it("navigates enabled matches without opening them and clears the filter from a row", async () => {
    const { run, user, search, list } = renderSearch();
    await user.type(search, "development");
    const [disabled, first, second] = list().getAllByRole<HTMLButtonElement>("button");
    expect(disabled.disabled).toBe(true);
    fireEvent.keyDown(search, { key: "ArrowDown", shiftKey: true });
    fireEvent.keyDown(search, { key: "Escape", isComposing: true });
    expect(search.value).toBe("development");
    expect(document.activeElement).toBe(search);

    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(first);
    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(second);
    await user.keyboard("{ArrowUp}");
    expect(document.activeElement).toBe(first);
    await user.keyboard("{ArrowUp}");
    expect(document.activeElement).toBe(search);
    await user.keyboard("{ArrowDown}{Escape}");
    expect(search.value).toBe("");
    expect(document.activeElement).toBe(search);
    expect(screen.getByRole("list").querySelector("mark")).toBeNull();
    expect(list().getAllByRole("button")).toHaveLength(remembered.length);
    expect(run).not.toHaveBeenCalled();
  });

  it("announces no matches and restores the remembered list with Clear filter", async () => {
    const { run, user, search, list } = renderSearch();
    await user.type(search, "unlisted{ArrowDown}{Enter}");
    expect(screen.getByRole("status").textContent).toMatch(/no matching/i);
    expect(document.activeElement).toBe(search);
    await user.click(screen.getByRole("button", { name: "Clear filter" }));
    expect(screen.queryByRole("status")).toBeNull();
    expect(search.value).toBe("");
    expect(document.activeElement).toBe(search);
    expect(list().getAllByRole("button")).toHaveLength(remembered.length);
    expect(run).not.toHaveBeenCalled();
  });

  it("starts each search at the top and accepts Enter only on a focused session", async () => {
    const { run, user, search } = renderSearch();
    const list = screen.getByRole("list", { name: "Remembered sessions" });
    list.scrollTop = 90;
    await user.type(search, "Development{Enter}");
    expect(list.scrollTop).toBe(0);
    expect(screen.getByText("3 of 5")).toBeTruthy();
    expect(run).not.toHaveBeenCalled();
    await user.keyboard("{ArrowDown}{Enter}");
    expect(run).toHaveBeenCalledExactlyOnceWith(COMMAND_IDS.selectSession, { session_key: sessionKey(client) });
  });

  it("offers shell creation and discovery without starting either on display", () => {
    const { props, run } = setup();
    render(<EmptyWorkspace {...props} />);
    expect(screen.queryByRole("list")).toBeNull();
    expect(run).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "New shell" }));
    fireEvent.click(screen.getByRole("button", { name: "Add existing session" }));
    expect(run.mock.calls).toEqual([[COMMAND_IDS.newShell, {}], [COMMAND_IDS.addExistingSession, {}]]);
  });

  it("opens the exact remembered session from its host and saved directory in workspace order", () => {
    const { props, run } = setup([local, remote]);
    render(<EmptyWorkspace {...props} />);
    const list = screen.getByRole("list", { name: "Remembered sessions" });
    const rows = within(list).getAllByRole("button");
    expect(rows.map((row) => row.getAttribute("type"))).toEqual(["button", "button"]);
    expect(within(rows[0]).getByText("Local")).toBeTruthy();
    expect(within(rows[1]).getByText("Development")).toBeTruthy();
    expect(within(list).getByRole("button", { name: "build Development ~/app" })).toBe(rows[1]);
    expect(within(rows[1]).getByTitle("~/app").textContent).toBe("~/app");
    expect(list.textContent).not.toContain("/workspace/app");
    fireEvent.click(rows[1]);
    expect(run).toHaveBeenCalledExactlyOnceWith(COMMAND_IDS.selectSession, { session_key: sessionKey(remote) });
  });

  it("omits ended and unavailable sessions and respects current command availability", () => {
    const { props, run } = setup([
      local, remote,
      { ...local, session_id: "ended", status: "exited" },
      { ...local, session_id: "gone", status: "missing" },
      { ...local, target: { kind: "ssh", destination: "away", unavailable: "unavailable" } },
      { ...local, target: { kind: "ssh", host_id: "absent", destination: "absent" } },
    ], (id, args) => id === COMMAND_IDS.addExistingSession || args.session_key === sessionKey(local));
    render(<EmptyWorkspace {...props} hosts={[host, { ...host, host_id: "absent", source: "unavailable" }]} />);
    const rows = within(screen.getByRole("list")).getAllByRole<HTMLButtonElement>("button");
    expect(rows).toHaveLength(2);
    expect(rows[0].disabled).toBe(false);
    expect(rows[1].disabled).toBe(true);
    const create = screen.getByRole<HTMLButtonElement>("button", { name: "New shell" });
    expect(create.disabled).toBe(true);
    fireEvent.click(create);
    fireEvent.click(rows[1]);
    expect(run).not.toHaveBeenCalled();

    const flow = Symbol("modal flow");
    act(() => props.dispatcher.setScope(flow, { commands: [] }));
    expect(rows[0].disabled).toBe(true);
    act(() => props.dispatcher.removeScope(flow));
    expect(rows[0].disabled).toBe(false);
  });
});
