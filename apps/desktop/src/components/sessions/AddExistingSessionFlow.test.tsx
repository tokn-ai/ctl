// @vitest-environment jsdom
import { StrictMode } from "react";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  ConnectionTarget,
  SessionListResponse,
  SessionSummary,
  WorkspaceHost,
} from "../../lib/types";
import { AddExistingSessionFlow } from "./AddExistingSessionFlow";
import { cancelSshProbe, probeSshHost } from "../../lib/tauri";

const list = vi.hoisted(() => vi.fn());
vi.mock("../../lib/tauri", async (original) => ({
  ...(await original<object>()),
  listSessions: list,
  probeSshHost: vi.fn(),
  cancelSshProbe: vi.fn().mockResolvedValue(undefined),
}));
const verify = vi.fn(async (target: ConnectionTarget) => target);
const remoteInfo = { remote_id: "remote-environment", agent_version: "0.1.0" };
const targets: ConnectionTarget[] = [
  { kind: "local" },
  { kind: "ssh", destination: "remote", host_id: "remote-id" },
];
function session(id: string): SessionSummary {
  return {
    target: targets[1],
    session_id: id,
    name: id,
    status: "running",
    next_sequence: "0",
    terminal_size: {
      columns: 80,
      rows: 24,
      pixel_width: null,
      pixel_height: null,
    },
  };
}
beforeEach(() => {
  list.mockReset();
  verify.mockReset().mockImplementation(async (target: ConnectionTarget) => target);
  vi.mocked(probeSshHost).mockReset().mockResolvedValue(remoteInfo);
  vi.mocked(cancelSshProbe).mockClear();
});
afterEach(cleanup);

function renderFlow({ known = [], hosts, initial_target, available = targets }: {
  known?: SessionSummary[];
  hosts?: WorkspaceHost[];
  initial_target?: ConnectionTarget;
  available?: ConnectionTarget[];
} = {}) {
  const onAdd = vi.fn().mockResolvedValue(undefined);
  const onRetrySave = vi.fn().mockResolvedValue(undefined);
  const onClose = vi.fn();
  const flow = (sessions: SessionSummary[], choices = available) => <AddExistingSessionFlow
    initial_target={initial_target} targets={choices} hosts={hosts} known={sessions} onVerifyHost={verify}
    onAdd={onAdd} onRetrySave={onRetrySave} onClose={onClose} />;
  const { rerender } = render(flow(known), { wrapper: StrictMode });
  return {
    onAdd, onRetrySave, onClose,
    updateKnown: (sessions: SessionSummary[]) => rerender(flow(sessions)),
    updateTargets: (choices: ConnectionTarget[]) => rerender(flow(known, choices)),
  };
}

describe("explicit discovery", () => {
  async function filteredBatch() {
    const sessions = ["build-one", "logs", "build-two", "other"].map(session);
    list.mockResolvedValue({ sessions, shell_states: {} });
    const user = userEvent.setup();
    const { onAdd, onClose } = renderFlow();
    await user.click(screen.getByRole("option", { name: "remote" }));
    const search = await screen.findByRole("searchbox");
    await user.click(screen.getByRole("checkbox", { name: /logs/ }));
    await user.type(search, "build");
    const review = () => user.click(screen.getByRole("button", { name: "Review selected" }));
    return { sessions, user, review, onAdd, onClose };
  }

  it("selects and clears only visible matches, returning to the filter when review empties", async () => {
    const { user, review, onAdd, onClose } = await filteredBatch();
    await user.click(screen.getByRole("checkbox", { name: /one/ }));
    await user.click(screen.getByRole("button", { name: /Select matches/ }));
    expect(screen.getAllByRole("checkbox", { checked: true })).toHaveLength(2);
    await user.click(screen.getByRole("button", { name: /Clear matches/ }));
    expect(screen.queryByRole("checkbox", { checked: true })).toBeNull();
    await review();
    expect(screen.getAllByRole("checkbox")).toHaveLength(1);
    await user.click(screen.getByRole("checkbox", { name: /logs/, checked: true }));
    const search = screen.getByRole<HTMLInputElement>("searchbox");
    expect(search.value).toBe("build");
    expect(document.activeElement).toBe(search);
    await user.clear(search);
    expect(screen.queryByRole("checkbox", { checked: true })).toBeNull();
    expect(onAdd).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
  });

  it("reviews hidden selections, restores the query on Escape and submits the edited batch", async () => {
    const { sessions, user, review, onAdd, onClose } = await filteredBatch();
    await user.click(screen.getByRole("button", { name: /Select matches/ }));
    await review();
    expect(screen.queryByRole("searchbox")).toBeNull();
    expect(screen.getAllByRole("checkbox")).toHaveLength(3);
    expect(document.activeElement).toBe(screen.getByRole("checkbox", { name: /one/ }));
    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(screen.getByRole("checkbox", { name: /logs/ }));
    await user.keyboard("{ArrowUp}{Enter}");
    expect(screen.queryByRole("checkbox", { name: /one/ })).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("checkbox", { name: /logs/, checked: true }));
    await user.keyboard("{Escape}");
    const search = screen.getByRole<HTMLInputElement>("searchbox");
    fireEvent.keyDown(search, { key: "Escape", repeat: true });
    expect(search.value).toBe("build");
    expect(document.activeElement).toBe(search);
    expect(onClose).not.toHaveBeenCalled();
    await review();
    await user.click(screen.getByRole("button", { name: "Add 2 sessions" }));
    expect(onAdd).toHaveBeenCalledExactlyOnceWith([
      { session: sessions[1], shell_state: null }, { session: sessions[2], shell_state: null },
    ]);
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("clears the review when a workspace refresh remembers the last selection", async () => {
    const sessions = ["release", "build"].map(session);
    list.mockResolvedValue({ sessions, shell_states: {} });
    const user = userEvent.setup();
    const { updateKnown, onAdd } = renderFlow();
    await user.click(screen.getByRole("option", { name: "remote" }));
    await user.click(await screen.findByRole("button", { name: "Select all" }));
    expect(screen.getAllByRole("checkbox", { checked: true })).toHaveLength(2);
    await user.click(screen.getByRole("button", { name: "Clear all" }));
    expect(screen.queryByRole("checkbox", { checked: true })).toBeNull();
    await user.click(screen.getByRole("checkbox", { name: /build/ }));
    await user.click(screen.getByRole("button", { name: "Review selected" }));
    updateKnown([sessions[1]]);
    expect(document.activeElement).toBe(screen.getByRole("searchbox"));
    updateKnown([]);
    await user.click(screen.getByRole("checkbox", { name: /release/ }));
    expect(screen.getByRole("checkbox", { name: /build/, checked: false })).toBeTruthy();
    expect(document.activeElement).toBe(screen.getByRole("checkbox", { name: /release/ }));
    updateKnown([sessions[0]]);
    expect(document.activeElement).toBe(screen.getByRole("searchbox"));
    expect(onAdd).not.toHaveBeenCalled();
  });

  it("keeps selections across filters and saves one batch in discovery order", async () => {
    const build = { ...session("shell-42"), name: "Build" };
    const logs = { ...session("shell-73"), name: "Logs" };
    const state = {
      cwd: "/workspace/client", cwd_display: "~/Projects/client", shell_type: "zsh",
      running_command: null, prompt_phase: "at_prompt", tui_hint: "unknown", revision: "2", observed_sequence: "3",
    } as const;
    list.mockResolvedValue({ sessions: [session("known"), build, session("unused"), logs], shell_states: { [build.session_id]: state } });
    const user = userEvent.setup();
    const { onAdd, onClose } = renderFlow({ known: [session("known")] });
    let finish!: () => void;
    onAdd.mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }));
    expect(list).not.toHaveBeenCalled();
    await user.click(screen.getByRole("option", { name: "remote" }));
    const search = await screen.findByRole<HTMLInputElement>("searchbox");
    expect(list).toHaveBeenCalledExactlyOnceWith(targets[1]);
    expect(screen.queryByRole("checkbox", { name: /\bknown\b/ })).toBeNull();
    await user.type(search, "LoGs{ArrowDown}");
    const log_box = screen.getByRole<HTMLInputElement>("checkbox", { name: /Logs/ });
    expect(document.activeElement).toBe(log_box);
    await user.keyboard(" ");
    expect(log_box.checked).toBe(true);
    await user.click(search);
    await user.keyboard("{Escape}");
    expect(search.value).toBe("");
    expect(screen.getAllByRole("checkbox")).toHaveLength(3);
    expect(onClose).not.toHaveBeenCalled();

    await user.type(search, "~/proJECTS{ArrowDown}");
    expect(screen.getAllByRole("checkbox")).toHaveLength(1);
    expect(document.activeElement).toBe(screen.getByRole("checkbox", { name: /Build/ }));
    await user.keyboard("{Enter}");
    await user.clear(search);
    await user.type(search, build.session_id);
    expect(screen.getAllByRole("checkbox")).toHaveLength(1);
    expect(screen.getByRole("checkbox", { name: /Build/, checked: true })).toBeTruthy();
    expect(onAdd).not.toHaveBeenCalled();
    const submit = screen.getByRole("button", { name: "Add 2 sessions" });
    await user.click(submit);
    fireEvent.click(submit);
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    fireEvent.mouseDown(screen.getByRole("dialog").parentElement!);
    expect(onAdd).toHaveBeenCalledExactlyOnceWith([
      { session: build, shell_state: state }, { session: logs, shell_state: null },
    ]);
    expect(onClose).not.toHaveBeenCalled();
    await act(async () => finish());
    expect(onClose).toHaveBeenCalledOnce();
    expect(list).toHaveBeenCalledOnce();
  });

  it("retains an optimistically added selection on write failure and retries only the save", async () => {
    const selected = session("release");
    list.mockResolvedValue({ sessions: [selected], shell_states: {} });
    const { onAdd, onRetrySave, onClose, updateKnown } = renderFlow();
    let fail!: (error: Error) => void;
    onAdd.mockReturnValueOnce(new Promise<void>((_, reject) => { fail = reject; }));
    fireEvent.click(screen.getByRole("option", { name: "remote" }));
    fireEvent.click(await screen.findByRole("checkbox", { name: /release/ }));
    fireEvent.click(screen.getByRole("button", { name: "Add 1 session" }));
    updateKnown([selected]);
    expect(onClose).not.toHaveBeenCalled();
    await act(async () => fail(new Error("Storage unavailable")));
    expect(screen.getByRole("dialog").textContent).toContain(selected.name);
    expect(screen.getByText(/Storage unavailable/)).toBeTruthy();
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Retry save" }));
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(onRetrySave).toHaveBeenCalledExactlyOnceWith();
    expect(onAdd).toHaveBeenCalledExactlyOnceWith([{ session: selected, shell_state: null }]);
    expect(list).toHaveBeenCalledOnce();
  });

  it("leaves the discovery step when all discovered sessions are already known", async () => {
    const known = [session("known")];
    list.mockResolvedValue({ sessions: known, shell_states: {} });
    const { onAdd, onClose } = renderFlow({ known });
    fireEvent.click(screen.getByRole("option", { name: "remote" }));
    await screen.findByText(/No additional running sessions/);
    fireEvent.click(screen.getByRole("option", { name: "Done" }));
    expect(onAdd).not.toHaveBeenCalled();
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("restores the filter and clicked host on Back and ignores late discovery results", async () => {
    let resolve!: (response: SessionListResponse) => void;
    list.mockImplementation(
      () =>
        new Promise((complete) => {
          resolve = complete;
        }),
    );
    const user = userEvent.setup();
    const { onAdd } = renderFlow();
    await user.keyboard("O");
    await user.click(screen.getByRole("option", { name: "remote", selected: false }));
    await waitFor(() => expect(list).toHaveBeenCalledOnce());
    await user.click(screen.getByRole("button", { name: "Previous step" }));
    await act(async () =>
      resolve({ sessions: [session("late")], shell_states: {} }),
    );
    const search = screen.getByRole<HTMLInputElement>("combobox", { name: "Filter hosts" });
    expect(document.activeElement).toBe(search);
    expect(search.value).toBe("O");
    const selected = screen.getByRole("option", { name: "remote", selected: true });
    expect(search.getAttribute("aria-activedescendant")).toBe(selected.id);
    expect(screen.queryByRole("checkbox", { name: /late/ })).toBeNull();
    expect(onAdd).not.toHaveBeenCalled();
    expect(list).toHaveBeenCalledTimes(1);
  });

  it("shows actionable authentication failures and empty results", async () => {
    list
      .mockRejectedValueOnce({ message: "Permission denied" })
      .mockResolvedValue({ sessions: [], shell_states: {} });
    renderFlow();
    fireEvent.click(screen.getByRole("option", { name: "remote" }));
    await screen.findByText("Permission denied");
    expect(screen.getByText(/Retry to reconnect/)).toBeTruthy();
    fireEvent.click(screen.getByRole("option", { name: "Retry discovery" }));
    await screen.findByText(/No additional running sessions/);
    expect(probeSshHost).toHaveBeenCalledTimes(2);
  });

  it("discovers local sessions without starting SSH authentication", async () => {
    list.mockResolvedValue({ sessions: [], shell_states: {} });
    renderFlow();
    fireEvent.click(screen.getByRole("option", { name: "local" }));
    await screen.findByText(/No additional running sessions/);
    expect(list).toHaveBeenCalledExactlyOnceWith(targets[0]);
    expect(probeSshHost).not.toHaveBeenCalled();
  });

  it("lists Local once on direct launch, with no implicit import or discovery on Back", async () => {
    list.mockResolvedValue({ sessions: [{ ...session("build"), target: targets[0] }], shell_states: {} });
    const { onAdd, onClose, updateTargets } = renderFlow({ initial_target: targets[0] });
    expect(screen.queryByRole("combobox", { name: "Filter hosts" })).toBeNull();
    await screen.findByRole("checkbox", { name: /build/, checked: false });
    updateTargets([{ kind: "local" }, targets[1]]);
    fireEvent.click(screen.getByRole("button", { name: "Previous step" }));
    expect(screen.getByRole("option", { name: "local", selected: true })).toBeTruthy();
    expect(list).toHaveBeenCalledExactlyOnceWith(targets[0]);
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(onAdd).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
  });

  it("requires a new choice when a missing launch host returns", async () => {
    const { updateTargets } = renderFlow({ initial_target: targets[1], available: [targets[0]] });
    expect(screen.getByRole("alert").textContent).toContain("no longer available");
    updateTargets(targets);
    expect(screen.getByRole("option", { name: "remote" })).toBeTruthy();
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(list).not.toHaveBeenCalled();
  });

  it("does not enumerate an endpoint that fails identity verification", async () => {
    verify.mockRejectedValue(new Error("The remote environment changed."));
    renderFlow();
    fireEvent.click(screen.getByRole("option", { name: "remote" }));
    await screen.findByText("The remote environment changed.");
    expect(list).not.toHaveBeenCalled();
  });

  const host: WorkspaceHost = {
    host_id: "remote-id", name: "Remote", preferred_method_id: "office",
    connection_methods: [
      { method_id: "home", name: "Home", target: { kind: "ssh", destination: "home" } },
      { method_id: "office", name: "Office", target: { kind: "ssh", destination: "office" } },
    ],
  };

  it("closes a direct SSH launch when method selection is cancelled", async () => {
    const user = userEvent.setup();
    const { onClose } = renderFlow({ hosts: [host], initial_target: targets[1] });
    expect(screen.getByRole("combobox", { name: "Filter connection methods" })).toBeTruthy();
    await user.keyboard("{Escape}");
    expect(onClose).toHaveBeenCalledOnce();
    expect(screen.queryByRole("combobox", { name: "Filter hosts" })).toBeNull();
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(list).not.toHaveBeenCalled();
  });

  it("cancels a direct SSH probe and ignores a late success", async () => {
    let finish!: (identity: typeof remoteInfo) => void;
    vi.mocked(probeSshHost).mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    const { onClose } = renderFlow({ initial_target: targets[1] });
    await waitFor(() => expect(probeSshHost).toHaveBeenCalledOnce());
    await userEvent.setup().keyboard("{Escape}");
    expect(cancelSshProbe).toHaveBeenCalledExactlyOnceWith(vi.mocked(probeSshHost).mock.calls[0][1]);
    await act(async () => finish(remoteInfo));
    expect(onClose).toHaveBeenCalledOnce();
    expect(verify).not.toHaveBeenCalled();
    expect(list).not.toHaveBeenCalled();
  });

  it("checks the selected host's identity before listing a direct SSH route", async () => {
    const remote = { kind: "ssh", destination: "remote", host_id: host.host_id,
      remote_info: { remote_id: "original", agent_version: "0.1.0" } } as const;
    renderFlow({ hosts: [host], initial_target: remote, available: [targets[0], remote] });
    fireEvent.click(screen.getByRole("option", { name: /Home/ }));
    await screen.findByText(/different remote environment/);
    expect(verify).not.toHaveBeenCalled();
    expect(list).not.toHaveBeenCalled();
  });

  it("clears the method filter independently and restores the original host query on Escape", async () => {
    const user = userEvent.setup();
    renderFlow({ hosts: [host] });
    const query = "ReMoTe  HoMe";
    await user.keyboard(query + "{Enter}");
    const methods = screen.getByRole("combobox", { name: "Filter connection methods" });
    expect(document.activeElement).toBe(methods);
    expect(methods).toHaveProperty("value", "HoMe");
    expect(screen.getByRole("option", { name: /Home/, selected: true })).toBeTruthy();
    expect(screen.queryByRole("option", { name: /Office/ })).toBeNull();
    await user.keyboard("{End}x");
    expect(methods).toHaveProperty("value", "HoMex");
    await user.click(screen.getByRole("button", { name: "Clear filter" }));
    expect(document.activeElement).toBe(methods);
    expect(methods).toHaveProperty("value", "");
    expect(screen.getByRole("option", { name: /Office/, selected: true })).toBeTruthy();
    await user.keyboard("{Escape}");
    const hosts = screen.getByRole("combobox", { name: "Filter hosts" });
    expect(document.activeElement).toBe(hosts);
    expect(hosts).toHaveProperty("value", query);
    expect(screen.getByRole("option", { name: "remote", selected: true })).toBeTruthy();
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(list).not.toHaveBeenCalled();
  });

  it.each(["picker", "direct"])("requires method selection and verification before listing and retrying from %s", async (launch) => {
    list.mockRejectedValueOnce(new Error("Connection interrupted")).mockResolvedValue({ sessions: [], shell_states: {} });
    let finish!: (target: ConnectionTarget) => void;
    verify.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    const user = userEvent.setup();
    const { onClose } = renderFlow({ hosts: [host], initial_target: launch === "direct" ? targets[1] : undefined });
    if (launch === "picker") await user.click(screen.getByRole("option", { name: "remote" }));
    expect(document.activeElement).toBe(screen.getByRole("combobox", { name: "Filter connection methods" }));
    expect(screen.getByRole("option", { name: /Office.*Preferred/, selected: true })).toBeTruthy();
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(list).not.toHaveBeenCalled();
    await user.click(screen.getByRole("option", { name: /Home/ }));
    await waitFor(() => expect(verify).toHaveBeenCalledOnce());
    expect(list).not.toHaveBeenCalled();
    const selected = { kind: "ssh", host_id: "remote-id", host_name: "Remote", method_id: "home", destination: "home" } as const;
    await act(async () => finish(selected));
    await screen.findByText("Connection interrupted");
    expect(list).toHaveBeenCalledExactlyOnceWith(selected);
    await user.click(screen.getByRole("option", { name: "Retry discovery" }));
    await screen.findByText(/No additional running sessions/);
    expect(screen.queryByRole("option", { name: /Office/ })).toBeNull();
    expect(vi.mocked(probeSshHost).mock.calls.map(([candidate]) => candidate)).toEqual([selected, selected]);
    expect(list).toHaveBeenCalledTimes(2);
    expect(host.preferred_method_id).toBe("office");
    await user.click(screen.getByRole("button", { name: "Previous step" }));
    expect(screen.getByRole("option", { name: "remote", selected: true })).toBeTruthy();
    await user.keyboard("{Enter}{Escape}");
    expect(screen.getByRole("option", { name: "remote", selected: true })).toBeTruthy();
    expect(onClose).not.toHaveBeenCalled();
    expect(list).toHaveBeenCalledTimes(2);
  });

  it("returns to host selection when the method picker is cancelled without discovering sessions", async () => {
    const user = userEvent.setup();
    const { onClose } = renderFlow({ hosts: [host] });
    await user.keyboard("o{ArrowDown}{Enter}");
    expect(screen.getByRole("option", { name: /Office.*Preferred/ })).toBeTruthy();
    await user.keyboard("{Escape}");
    expect(screen.getByRole("dialog", { name: "Add existing session — host" })).toBeTruthy();
    const search = screen.getByRole<HTMLInputElement>("combobox", { name: "Filter hosts" });
    expect(document.activeElement).toBe(search);
    expect(search.value).toBe("o");
    expect(screen.getByRole("option", { name: "remote", selected: true })).toBeTruthy();
    expect(list).not.toHaveBeenCalled();
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
  });
});
