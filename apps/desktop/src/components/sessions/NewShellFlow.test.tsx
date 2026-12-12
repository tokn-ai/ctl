// @vitest-environment jsdom
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { StrictMode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ConnectionTarget, WorkspaceHost } from "../../lib/types";
import { NewShellFlow } from "./NewShellFlow";
import { probeSshHost, cancelSshProbe } from "../../lib/tauri";

vi.mock("../../lib/tauri", async (original) => ({
  ...(await original<object>()),
  probeSshHost: vi.fn(),
  cancelSshProbe: vi.fn(),
}));
const remoteInfo = { remote_id: "remote-environment", agent_version: "0.1.0" };
beforeEach(() => {
  vi.mocked(probeSshHost).mockReset().mockResolvedValue(remoteInfo);
  vi.mocked(cancelSshProbe).mockReset().mockResolvedValue(undefined);
});

const local: ConnectionTarget = { kind: "local" };
const remote: ConnectionTarget = {
  kind: "ssh",
  host_id: "remote-id",
  destination: "remote",
  hostname: "127.0.0.1",
  port: 2222,
  user: "ctmux",
  identity_file: "/keys/test",
};

afterEach(cleanup);

function setup(overrides: Partial<Parameters<typeof NewShellFlow>[0]> = {}) {
  const create = vi
    .fn<
      (
        target: ConnectionTarget,
        working_directory: string | null,
      ) => Promise<void>
    >()
    .mockResolvedValue(undefined);
  const close = vi.fn();
  const verify = vi.fn(async (target: ConnectionTarget) => target);
  const props = { targets: [remote, local], onVerifyHost: verify, onCreate: create, onClose: close, ...overrides };
  const view = render(
    <StrictMode>
      <NewShellFlow {...props} />
    </StrictMode>,
  );
  return { create, close, verify, props, view, user: userEvent.setup() };
}

describe("new-shell quick-input flow", () => {
  it("starts at the directory prompt for a host shortcut without creating early", async () => {
    const { create, user } = setup({ initial_target_key: "local" });
    expect(screen.queryByRole("option", { name: "Local" })).toBeNull();
    expect(document.activeElement).toBe(screen.getByLabelText("Working directory"));
    expect(create).not.toHaveBeenCalled();
    await user.type(screen.getByLabelText("Working directory"), "/work");
    await user.keyboard("{Enter}");
    expect(create).toHaveBeenCalledWith(local, "/work");
  });


  it("returns to the shortcut host without probing it until directory submission", async () => {
    const { create, user } = setup({ initial_target_key: "host:remote-id" });
    expect(screen.getByLabelText("Working directory")).toBeTruthy();
    expect(screen.queryByRole("option", { name: "Local" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Previous step" }));
    expect(screen.getByRole("option", { name: "remote", selected: true })).toBeTruthy();
    expect(document.activeElement).toBe(screen.getByRole("combobox"));
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(create).not.toHaveBeenCalled();
  });

  it("defaults to Local and accepts a blank home directory with the keyboard", async () => {
    const { create, close, user } = setup();
    expect(document.activeElement).toBe(screen.getByRole("combobox", { name: "Filter hosts" }));
    expect(screen.getByRole("option", { name: "Local", selected: true })).toBeTruthy();
    expect(create).not.toHaveBeenCalled();
    await user.keyboard("{Enter}");
    expect(document.activeElement).toBe(
      screen.getByLabelText("Working directory"),
    );
    expect(create).not.toHaveBeenCalled();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(close).toHaveBeenCalledOnce());
    expect(create).toHaveBeenCalledExactlyOnceWith(local, null);
  });

  it("preserves the host search, keyboard selection and directory draft through Back", async () => {
    const other: ConnectionTarget = { kind: "ssh", host_id: "cache", destination: "remote-cache" };
    const { create, close, user } = setup({ targets: [local, other, remote] });
    await user.keyboard("ReMoTe{ArrowDown}{Enter}");
    await user.type(
      screen.getByLabelText("Working directory"),
      "  /work/my project  ",
    );
    await user.click(screen.getByRole("button", { name: "Previous step" }));
    expect(create).not.toHaveBeenCalled();
    const search = screen.getByRole<HTMLInputElement>("combobox", { name: "Filter hosts" });
    expect(document.activeElement).toBe(search);
    expect(search.value).toBe("ReMoTe");
    const selected = screen.getByRole("option", { name: "remote", selected: true });
    expect(search.getAttribute("aria-activedescendant")).toBe(selected.id);
    await user.keyboard("{Enter}");
    expect(
      (screen.getByLabelText("Working directory") as HTMLInputElement).value,
    ).toBe("  /work/my project  ");
    await user.click(screen.getByRole("button", { name: "Create shell" }));
    await waitFor(() => expect(close).toHaveBeenCalledOnce());
    expect(create).toHaveBeenCalledExactlyOnceWith(remote, "/work/my project");
  });

  it("starts a fresh flow with an empty filter and Local selected", async () => {
    const { user, view, close } = setup();
    await user.keyboard("remote{Enter}{Escape}");
    expect(close).toHaveBeenCalledOnce();
    view.unmount();
    setup();
    expect(screen.getByRole<HTMLInputElement>("combobox", { name: "Filter hosts" }).value).toBe("");
    expect(screen.getByRole("option", { name: "Local", selected: true })).toBeTruthy();
  });

  it.each(["host", "directory"])(
    "cancels the %s step without creating a session",
    async (step) => {
      const { create, close, user } = setup();
      if (step === "directory") await user.keyboard("{Enter}");
      await user.keyboard("{Escape}");
      expect(close).toHaveBeenCalledOnce();
      expect(create).not.toHaveBeenCalled();
    },
  );

  it("shows creation errors inline and retains inputs for an explicit retry", async () => {
    const { create, close, user } = setup();
    create.mockRejectedValueOnce({ message: "Directory does not exist" });
    await user.click(screen.getByRole("option", { name: "remote" }));
    await user.type(
      screen.getByLabelText("Working directory"),
      "/missing{Enter}",
    );
    expect((await screen.findByRole("alert")).textContent).toBe(
      "Directory does not exist",
    );
    expect(close).not.toHaveBeenCalled();
    expect(
      (screen.getByLabelText("Working directory") as HTMLInputElement).value,
    ).toBe("/missing");
    await user.clear(screen.getByLabelText("Working directory"));
    await user.type(
      screen.getByLabelText("Working directory"),
      "/exists{Enter}",
    );
    await waitFor(() => expect(close).toHaveBeenCalledOnce());
    expect(create).toHaveBeenCalledTimes(2);
    expect(create).toHaveBeenLastCalledWith(remote, "/exists");
  });

  it("blocks repeated submission, Escape, and backdrop dismissal after creation starts", async () => {
    const { create, close, user } = setup();
    let resolve!: () => void;
    create.mockImplementationOnce(
      () =>
        new Promise<void>((done) => {
          resolve = done;
        }),
    );
    await user.keyboard("{Enter}");
    const form = screen.getByLabelText("Working directory").closest("form")!;
    act(() => {
      fireEvent.submit(form);
      fireEvent.submit(form);
    });
    expect(screen.getByRole("status").textContent).toContain(
      "Creating and opening",
    );
    expect(
      (screen.getByLabelText("Cancel quick input") as HTMLButtonElement)
        .disabled,
    ).toBe(true);
    await user.keyboard("{Enter}{Escape}");
    fireEvent.mouseDown(screen.getByRole("dialog").parentElement!);
    expect(create).toHaveBeenCalledOnce();
    expect(close).not.toHaveBeenCalled();
    await act(async () => resolve());
    expect(close).toHaveBeenCalledOnce();
  });

  it("ignores a late completion after unmount without pretending to cancel creation", async () => {
    const { create, close, view, user } = setup();
    let resolve!: () => void;
    create.mockImplementationOnce(
      () =>
        new Promise<void>((done) => {
          resolve = done;
        }),
    );
    await user.keyboard("{Enter}{Enter}");
    view.unmount();
    await act(async () => resolve());
    expect(create).toHaveBeenCalledOnce();
    expect(close).not.toHaveBeenCalled();
  });

  it("requires another explicit host choice if the selected host disappears", async () => {
    const { create, props, view, user } = setup();
    await user.keyboard("o");
    await user.click(screen.getByRole("option", { name: "remote" }));
    view.rerender(
      <StrictMode>
        <NewShellFlow {...props} targets={[local]} />
      </StrictMode>,
    );
    expect(screen.getByRole("alert").textContent).toContain(
      "no longer available",
    );
    const search = screen.getByRole<HTMLInputElement>("combobox", { name: "Filter hosts" });
    expect(document.activeElement).toBe(search);
    expect(search.value).toBe("o");
    expect(search.hasAttribute("aria-activedescendant")).toBe(false);
    await user.keyboard("{Enter}");
    expect(screen.queryByLabelText("Working directory")).toBeNull();
    view.rerender(<StrictMode><NewShellFlow {...props} /></StrictMode>);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByRole("combobox")).toBe(search);
    expect(screen.queryByLabelText("Working directory")).toBeNull();
    expect(create).not.toHaveBeenCalled();
    await user.click(screen.getByRole("option", { name: "Local" }));
    await user.keyboard("{Enter}");
    expect(create).toHaveBeenCalledExactlyOnceWith(local, null);
  });

  it("waits for SSH verification and creates once using its returned connection method", async () => {
    const { create, close, verify, user } = setup();
    let finish!: (identity: typeof remoteInfo) => void;
    vi.mocked(probeSshHost).mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    const verified: ConnectionTarget = { ...remote, method_id: "office", remote_info: remoteInfo };
    verify.mockResolvedValue(verified);
    await user.click(screen.getByRole("option", { name: "remote" }));
    await user.type(screen.getByLabelText("Working directory"), "/work/project{Enter}");
    await waitFor(() => expect(probeSshHost).toHaveBeenCalledOnce());
    await user.keyboard("{Enter}{Enter}");
    expect(create).not.toHaveBeenCalled();
    await act(async () => finish(remoteInfo));
    await waitFor(() => expect(close).toHaveBeenCalledOnce());
    expect(create).toHaveBeenCalledExactlyOnceWith(verified, "/work/project");
  });

  it("does not create a shell when the host identity cannot be verified", async () => {
    const { create, verify, close, user } = setup();
    verify.mockRejectedValue(new Error("This method reaches a different remote environment."));
    await user.click(screen.getByRole("option", { name: "remote" }));
    await user.type(screen.getByLabelText("Working directory"), "/work{Enter}");
    await screen.findByText(/different remote environment/);
    expect(create).not.toHaveBeenCalled();
    expect(close).not.toHaveBeenCalled();
    await user.keyboard("{Escape}");
    expect((screen.getByLabelText("Working directory") as HTMLInputElement).value).toBe("/work");
  });

  it("cancels a pending SSH probe on unmount without creating from its late result", async () => {
    const { create, verify, view, user } = setup();
    let finish!: (identity: typeof remoteInfo) => void;
    vi.mocked(probeSshHost).mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    await user.click(screen.getByRole("option", { name: "remote" }));
    await user.keyboard("{Enter}");
    await waitFor(() => expect(probeSshHost).toHaveBeenCalledOnce());
    view.unmount();
    expect(cancelSshProbe).toHaveBeenCalledOnce();
    await act(async () => finish(remoteInfo));
    expect(verify).not.toHaveBeenCalled();
    expect(create).not.toHaveBeenCalled();
  });

  const host: WorkspaceHost = {
    host_id: "remote-id", name: "Remote", preferred_method_id: "office",
    connection_methods: [
      { method_id: "office", name: "Office", target: { kind: "ssh", destination: "office" } },
      { method_id: "home", name: "Home", target: { kind: "ssh", destination: "home" } },
    ],
  };

  it("carries only the hidden method term through directory submission", async () => {
    const { user, create, close } = setup({ hosts: [host] });
    await user.keyboard("ReMoTe HoMe{Enter}");
    await user.type(screen.getByLabelText("Working directory"), "/work{Enter}");
    const search = screen.getByRole("combobox", { name: "Filter connection methods" });
    expect(document.activeElement).toBe(search);
    expect(search).toHaveProperty("value", "HoMe");
    expect(screen.getByRole("option", { name: /Home/, selected: true })).toBeTruthy();
    expect(screen.getAllByRole("option")).toHaveLength(1);
    expect(probeSshHost).not.toHaveBeenCalled();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(close).toHaveBeenCalledOnce());
    const home = expect.objectContaining({ method_id: "home", destination: "home" });
    expect(probeSshHost).toHaveBeenCalledExactlyOnceWith(home, expect.any(String), expect.any(Function));
    expect(create).toHaveBeenCalledExactlyOnceWith(home, "/work");
  });

  it("does not switch routes when the matching method disappears at the directory step", async () => {
    const { user, create, view, props } = setup({ hosts: [host] });
    await user.keyboard("remote home{Enter}");
    await user.type(screen.getByLabelText("Working directory"), "/work");
    const remaining = { ...host, connection_methods: [host.connection_methods[0]] };
    view.rerender(<StrictMode><NewShellFlow {...props} hosts={[remaining]} /></StrictMode>);
    await user.keyboard("{Enter}");
    const search = screen.getByRole("combobox", { name: "Filter connection methods" });
    expect(search).toHaveProperty("value", "home");
    expect(search.hasAttribute("aria-activedescendant")).toBe(false);
    await user.keyboard("{Enter}");
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(create).not.toHaveBeenCalled();
  });

  it("chooses a method after directory submission and creates through that method", async () => {
    const { create, close, user } = setup({ hosts: [host] });
    await user.click(screen.getByRole("option", { name: "remote" }));
    await user.type(screen.getByLabelText("Working directory"), "/work/project{Enter}");
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(create).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(screen.getByRole("combobox", { name: "Filter connection methods" }));
    expect(screen.getByRole("option", { name: /Office.*Preferred/, selected: true })).toBeTruthy();
    await user.click(screen.getByRole("option", { name: /Home/ }));
    await waitFor(() => expect(close).toHaveBeenCalledOnce());
    expect(create).toHaveBeenCalledExactlyOnceWith({
      kind: "ssh", host_id: "remote-id", host_name: "Remote", method_id: "home", destination: "home",
    }, "/work/project");
    expect(host.preferred_method_id).toBe("office");
  });

  it("retains the directory when method selection is cancelled and creates only after resubmission", async () => {
    const { create, close, user } = setup({ hosts: [host] });
    await user.click(screen.getByRole("option", { name: "remote" }));
    await user.type(screen.getByLabelText("Working directory"), "/work/project{Enter}");
    await user.keyboard("{Escape}");
    expect(screen.getByLabelText("Working directory")).toHaveProperty("value", "/work/project");
    expect(create).not.toHaveBeenCalled();
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(close).not.toHaveBeenCalled();
    await user.keyboard("{Enter}");
    await user.click(screen.getByRole("option", { name: /Office.*Preferred/ }));
    await waitFor(() => expect(close).toHaveBeenCalledOnce());
    expect(create).toHaveBeenCalledOnce();
    expect(create).toHaveBeenCalledWith(expect.objectContaining({ method_id: "office" }), "/work/project");
  });
});
