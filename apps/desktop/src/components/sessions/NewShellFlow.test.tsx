// @vitest-environment jsdom
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { StrictMode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LOCAL_WSL_TARGET, localTargets, sessionKey } from "../../features/targets/targets";
import type { ConnectionTarget, SessionSummary, ShellStateSummary, WorkspaceHost } from "../../lib/types";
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

function recentFolders() {
  const sessions: SessionSummary[] = [];
  const shell_states = new Map<string, ShellStateSummary>();
  function add(target: ConnectionTarget, name: string, folder: string) {
    const session: SessionSummary = {
      target, session_id: name, name, status: "running", next_sequence: "1",
      terminal_size: { columns: 80, rows: 24, pixel_width: null, pixel_height: null },
    };
    sessions.push(session);
    shell_states.set(sessionKey(session), {
      shell_type: "zsh", cwd: `/work/${folder}`, cwd_display: `~/${folder}`,
      prompt_phase: "at_prompt", running_command: null, tui_hint: "inline", revision: "1", observed_sequence: "1",
    });
  }
  add(local, "Editor", "Release notes");
  add(local, "Logs", "Archive");
  add(remote, "Builder", "Build  files");
  return { sessions, shell_states };
}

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
  describe("Windows", () => {
    beforeEach(() => {
      vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
    });
    afterEach(() => { vi.restoreAllMocks(); });

    it.each(["cmd", "powershell", "pwsh", "wsl", "mingw"])("submits the %s profile on Local", async (profile) => {
      const { user, create, verify } = setup({ targets: localTargets(), initial_target: local });
      const shell = screen.getByRole("combobox", { name: "Shell" });
      expect(shell).toHaveProperty("value", "cmd");
      await user.selectOptions(shell, profile);
      const path = profile === "wsl" ? "/home/工作/test dir" : "C:\\work\\my dir";
      await user.type(screen.getByLabelText("Working directory"), path);
      await user.keyboard("{Enter}");
      expect(create).toHaveBeenCalledExactlyOnceWith(local, path, profile);
      expect(verify).not.toHaveBeenCalled();
      expect(probeSshHost).not.toHaveBeenCalled();
    });

    it.each(["review", "suggestion"])("selects WSL for a reported Linux folder on Local (%s)", async (source) => {
      const path = "/work/Release notes";
      const { user, create } = setup({
        targets: localTargets(), initial_target: local, folders: recentFolders(),
        initial_directory: source === "review" ? path : undefined,
      });
      const shell = screen.getByRole("combobox", { name: "Shell" });
      if (source === "suggestion") {
        expect(shell).toHaveProperty("value", "cmd");
        await user.click(screen.getByRole("option", { name: /Release notes/ }));
      }
      expect(shell).toHaveProperty("value", "wsl");
      expect(screen.getByLabelText("Working directory")).toHaveProperty("value", path);
      await user.keyboard("{Enter}");
      expect(create).toHaveBeenCalledExactlyOnceWith(local, path, "wsl");
    });

    it("keeps a failed profile editable and clears it when launching the WSL host", async () => {
      const { create, user, verify } = setup({ targets: [...localTargets(), remote], initial_target: local });
      create.mockRejectedValueOnce(new Error("PowerShell was not found"));
      await user.selectOptions(screen.getByLabelText("Shell"), "pwsh");
      await user.click(screen.getByRole("button", { name: "Create shell" }));
      expect(await screen.findByText("PowerShell was not found")).toBeTruthy();
      expect(screen.getByLabelText("Shell")).toHaveProperty("value", "pwsh");
      await user.click(screen.getByRole("button", { name: "Change host" }));
      await user.keyboard("local-wsl");
      await user.click(screen.getByRole("option", { name: /Local WSL/ }));
      expect(screen.queryByLabelText("Shell")).toBeNull();
      expect(screen.getByText(/default WSL distribution/)).toBeTruthy();
      await user.keyboard("{Enter}");
      expect(create).toHaveBeenLastCalledWith(LOCAL_WSL_TARGET, null);
      expect(verify).not.toHaveBeenCalled();
      expect(probeSshHost).not.toHaveBeenCalled();
    });

    it("does not offer local profiles on an SSH host", () => {
      setup({ initial_target: remote });
      expect(screen.queryByLabelText("Shell")).toBeNull();
    });
  });

  it("starts at the directory prompt for a host shortcut without creating early", async () => {
    const { create, user } = setup({ initial_target: local });
    expect(screen.queryByLabelText("Shell")).toBeNull();
    expect(screen.queryByRole("option", { name: "Local" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Show session folders" })).toBeNull();
    expect(document.activeElement).toBe(screen.getByLabelText("Working directory"));
    expect(create).not.toHaveBeenCalled();
    await user.type(screen.getByLabelText("Working directory"), "/work");
    await user.keyboard("{Enter}");
    expect(create).toHaveBeenCalledWith(local, "/work");
  });

  it("wraps the directory visually but submits one path with a deliberate Enter", async () => {
    const { user, create } = setup({ initial_target: local });
    const field = screen.getByRole("textbox", { name: "Working directory" });
    expect(field.getAttribute("aria-multiline")).toBe("false");
    const path = "/project/" + "folder/".repeat(16) + "release files";
    await user.paste(path + "\r\n");
    await user.keyboard("{Shift>}{Enter}{/Shift}");
    fireEvent.keyDown(field, { key: "Enter", repeat: true });
    fireEvent.keyDown(field, { key: "Enter", isComposing: true });
    expect(field).toHaveProperty("value", path);
    expect(create).not.toHaveBeenCalled();
    await user.keyboard("{Enter}");
    expect(create).toHaveBeenCalledExactlyOnceWith(local, path);
  });

  it("opens a saved remote folder for review and cancels without contacting the host", async () => {
    const { create, verify, close, user } = setup({
      initial_target: remote, initial_directory: "/work/Build  files", folders: recentFolders(),
    });
    expect(screen.getByRole("dialog", { name: "New shell on remote" })).toBeTruthy();
    const field = screen.getByLabelText("Working directory");
    expect(document.activeElement).toBe(field);
    expect(field).toHaveProperty("value", "/work/Build  files");
    await user.keyboard("{End}/draft{Escape}");
    expect(close).toHaveBeenCalledExactlyOnceWith("cancelled");
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(verify).not.toHaveBeenCalled();
    expect(create).not.toHaveBeenCalled();
  });

  it("shows a chosen path once and reopens alternatives without erasing the draft", async () => {
    const original = "/work/Release notes";
    const { user, create } = setup({
      initial_target: local, initial_directory: original, folders: recentFolders(),
    });
    const field = screen.getByRole("textbox", { name: "Working directory" });
    expect(field.hasAttribute("aria-controls")).toBe(false);
    expect(field.getAttribute("aria-haspopup")).toBe("listbox");
    expect(screen.queryByRole("listbox")).toBeNull();
    await user.keyboard("{ArrowUp}");
    expect(field.getAttribute("aria-controls")).toBe(screen.getByRole("listbox").id);
    expect(screen.getAllByRole("option")).toHaveLength(2);
    expect(field).toHaveProperty("value", original);
    expect(field.getAttribute("aria-activedescendant")).toBe(screen.getByRole("option", { name: /Logs/ }).id);
    await user.keyboard("{Enter}");
    expect(field).toHaveProperty("value", "/work/Archive");
    expect(field.hasAttribute("aria-controls")).toBe(false);
    expect(field.hasAttribute("aria-activedescendant")).toBe(false);
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(create).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Clear working directory" }));
    expect(screen.getAllByRole("option")).toHaveLength(2);
    expect(document.activeElement).toBe(field);
    expect(field).toHaveProperty("value", "");
  });

  it("browses by pointer without replacing the exact chosen path or submitting on Escape", async () => {
    const original = "/work/Release notes ";
    const { user, create, close } = setup({
      initial_target: local, initial_directory: original, folders: recentFolders(),
    });
    const field = screen.getByLabelText("Working directory");
    const toggle = screen.getByRole("button", { name: "Show session folders" });
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    await user.click(toggle);
    expect(document.activeElement).toBe(field);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(toggle.getAttribute("aria-controls")).toBe(screen.getByRole("listbox").id);
    expect(screen.queryByRole("option", { selected: true })).toBeNull();
    await user.keyboard("{ArrowDown}{Escape}");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(field).toHaveProperty("value", original);
    expect(document.activeElement).toBe(field);
    expect(close).not.toHaveBeenCalled();
    expect(create).not.toHaveBeenCalled();
    await user.keyboard("{Enter}");
    expect(create).toHaveBeenCalledExactlyOnceWith(local, original);
  });

  it("can browse from an edited remote path with no matches and close the list without contacting SSH", async () => {
    const { user, create, verify, close } = setup({ initial_target: remote, folders: recentFolders() });
    const field = screen.getByLabelText("Working directory");
    await user.keyboard("/work/unlisted");
    const show = () => user.click(screen.getByRole("button", { name: "Show session folders" }));
    await show();
    expect(screen.getAllByRole("option")).toHaveLength(1);
    await user.click(screen.getByRole("button", { name: "Hide session folders" }));
    expect(field).toHaveProperty("value", "/work/unlisted");
    expect(document.activeElement).toBe(field);
    await show();
    await user.click(screen.getByRole("option", { name: /Builder/ }));
    expect(field).toHaveProperty("value", "/work/Build  files");
    expect(screen.queryByRole("listbox")).toBeNull();
    await show();
    await user.keyboard("{Escape}");
    expect(close).not.toHaveBeenCalled();
    await user.keyboard("{Escape}");
    expect(close).toHaveBeenCalledExactlyOnceWith("cancelled");
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(verify).not.toHaveBeenCalled();
    expect(create).not.toHaveBeenCalled();
  });

  it.each([
    { key: "ArrowDown", name: /Editor/, path: "/work/Release notes" },
    { key: "ArrowUp", name: /Logs/, path: "/work/Archive" },
  ])("uses $key to browse all folders from an unmatched path before accepting a choice", async ({ key, name, path }) => {
    const { user, create } = setup({ initial_target: local, folders: recentFolders() });
    const field = screen.getByLabelText("Working directory");
    await user.keyboard("/work/unlisted");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(screen.getByText(/Press ↑ or ↓ to browse session folders/)).toBeTruthy();
    await user.keyboard(`{${key}}`);
    expect(screen.getAllByRole("option")).toHaveLength(2);
    expect(field.getAttribute("aria-activedescendant")).toBe(screen.getByRole("option", { name, selected: true }).id);
    expect(field).toHaveProperty("value", "/work/unlisted");
    await user.keyboard("{Enter}");
    expect(field).toHaveProperty("value", path);
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(create).not.toHaveBeenCalled();
    await user.keyboard("{Enter}");
    expect(create).toHaveBeenCalledExactlyOnceWith(local, path);
  });

  it("keeps the remote draft when escaping from alternatives and leaves modified and composing arrows alone", async () => {
    const { user, create, verify, close } = setup({ initial_target: remote, folders: recentFolders() });
    const field = screen.getByLabelText("Working directory");
    await user.keyboard("/work/unlisted");
    expect(fireEvent.keyDown(field, { key: "ArrowUp", shiftKey: true })).toBe(true);
    expect(fireEvent.keyDown(field, { key: "ArrowDown", isComposing: true })).toBe(true);
    expect(screen.queryByRole("listbox")).toBeNull();
    await user.keyboard("{ArrowDown}");
    expect(screen.getByRole("option", { name: /Builder/, selected: true })).toBeTruthy();
    await user.keyboard("{Escape}");
    expect(document.activeElement).toBe(field);
    expect(field).toHaveProperty("value", "/work/unlisted");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(close).not.toHaveBeenCalled();
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(verify).not.toHaveBeenCalled();
    expect(create).not.toHaveBeenCalled();
  });

  it("leaves arrow keys to the editor when the host has no session folders", () => {
    setup({ initial_target: local });
    const field = screen.getByLabelText("Working directory");
    expect(fireEvent.keyDown(field, { key: "ArrowDown" })).toBe(true);
    expect(fireEvent.keyDown(field, { key: "ArrowUp" })).toBe(true);
    expect(field.hasAttribute("aria-activedescendant")).toBe(false);
  });

  it("makes the Escape button dismiss the alternatives just like its shortcut", async () => {
    const { user, create, close } = setup({
      initial_target: local, initial_directory: "/work", folders: recentFolders(),
    });
    await user.keyboard("{ArrowDown}");
    await user.click(screen.getByRole("button", { name: "Cancel quick input" }));
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(close).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(screen.getByLabelText("Working directory"));
    await user.click(screen.getByRole("button", { name: "Cancel quick input" }));
    expect(close).toHaveBeenCalledExactlyOnceWith("cancelled");
    expect(create).not.toHaveBeenCalled();
  });

  it("marks one shared current folder, even when matching another session, without selecting it", async () => {
    const folders = recentFolders();
    const editor = sessionKey(folders.sessions[0]);
    folders.shell_states.set(sessionKey(folders.sessions[1]), folders.shell_states.get(editor)!);
    const { user, create } = setup({ initial_target: local, folders: {
      ...folders, active_key: editor, current_folder: { target: local, cwd: "/work/Release notes" },
    } });
    const row = screen.getByRole("option", { name: /Current · Editor \+1/, selected: false });
    expect(within(row).getByText("Current")).toBeTruthy();
    expect(screen.getByLabelText("Working directory")).toHaveProperty("value", "");
    await user.keyboard("Logs");
    expect(screen.getByRole("option", { name: /Current · Logs \+1/, selected: false })).toBeTruthy();
    expect(create).not.toHaveBeenCalled();
  });

  it("leaves identical paths on different hosts and replacement environments unmarked", () => {
    const folders = recentFolders();
    const current_folder = { target: { ...remote, remote_info: remoteInfo }, cwd: "/work/Build  files" };
    const { view, props } = setup({ initial_target: remote, folders: { ...folders, current_folder },
      targets: [current_folder.target] });
    expect(screen.getByRole("option", { name: /Current/ })).toBeTruthy();
    for (const target of [{ ...remote, host_id: "other" }, { ...remote, remote_info: { ...remoteInfo, remote_id: "other" } }]) {
      view.rerender(<StrictMode><NewShellFlow {...props} folders={{ ...folders, current_folder: {
        target, cwd: current_folder.cwd,
      } }} /></StrictMode>);
      expect(screen.getByRole("option", { name: /Builder/ })).toBeTruthy();
      expect(screen.queryByText("Current")).toBeNull();
    }
  });

  it("keeps an edited initial folder with its host through Change host", async () => {
    const { user, create, close } = setup({
      initial_target: remote, initial_directory: "/work/Build  files",
    });
    const changeHost = () => user.click(screen.getByRole("button", { name: "Change host" }));
    await user.keyboard("{End}/draft");
    await changeHost();
    await user.click(screen.getByRole("option", { name: "Local" }));
    expect(screen.getByLabelText("Working directory")).toHaveProperty("value", "");
    await changeHost();
    await user.click(screen.getByRole("option", { name: "remote" }));
    expect(screen.getByLabelText("Working directory")).toHaveProperty("value", "/work/Build  files/draft");
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(create).not.toHaveBeenCalled();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(close).toHaveBeenCalledExactlyOnceWith("created"));
    expect(create).toHaveBeenCalledExactlyOnceWith(remote, "/work/Build  files/draft");
  });

  it("does not seed a replacement host if its identity changed before the dialog opened", () => {
    const { create } = setup({
      initial_target: { ...remote, remote_info: remoteInfo }, initial_directory: "/work/project",
      targets: [{ ...remote, remote_info: { ...remoteInfo, remote_id: "replacement" } }],
    });
    expect(screen.getByLabelText("Working directory")).toHaveProperty("value", "");
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(create).not.toHaveBeenCalled();
  });

  it("never reuses the initial directory for a different environment with the same host ID", () => {
    const original = { ...remote, remote_info: remoteInfo };
    const { create, view, props } = setup({
      initial_target: original, initial_directory: "/work/project", targets: [original],
    });
    expect(screen.getByLabelText("Working directory")).toHaveProperty("value", "/work/project");
    const replacement = { ...original, remote_info: { ...remoteInfo, remote_id: "replacement" } };
    view.rerender(<StrictMode><NewShellFlow {...props} targets={[replacement]} /></StrictMode>);
    expect(screen.getByLabelText("Working directory")).toHaveProperty("value", "");
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(create).not.toHaveBeenCalled();
  });

  it("preserves the exact initial folder on submit and offers a correction after failure", async () => {
    const directory = "/work/Release notes ";
    const { create, user, close } = setup({ initial_target: local, initial_directory: directory });
    create.mockRejectedValueOnce({ message: "Directory does not exist" });
    await user.keyboard("{Enter}");
    expect((await screen.findByRole("alert")).textContent).toBe("Directory does not exist");
    expect(create).toHaveBeenCalledExactlyOnceWith(local, directory);
    expect(close).not.toHaveBeenCalled();
    expect(screen.getByLabelText("Working directory")).toHaveProperty("value", directory);
    await user.keyboard("{End}{Backspace}{Enter}");
    await waitFor(() => expect(close).toHaveBeenCalledExactlyOnceWith("created"));
    expect(create).toHaveBeenLastCalledWith(local, "/work/Release notes");
  });

  it("returns to the shortcut host without probing it until directory submission", async () => {
    const { create, user } = setup({ initial_target: remote });
    expect(screen.getByRole("dialog", { name: "New shell on remote" })).toBeTruthy();
    expect(document.activeElement).toBe(screen.getByLabelText("Working directory"));
    expect(screen.queryByRole("option", { name: "Local" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Change host" }));
    expect(screen.getByRole("dialog", { name: "New shell — Choose a host" })).toBeTruthy();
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
    await waitFor(() => expect(close).toHaveBeenCalledExactlyOnceWith("created"));
    expect(create).toHaveBeenCalledExactlyOnceWith(local, null);
  });

  it("filters by session and folder, then fills the editable raw path before Enter creates", async () => {
    const { user, create } = setup({ folders: recentFolders(), initial_target: local });
    const field = screen.getByRole("textbox", { name: "Working directory" });
    expect(screen.getAllByRole("option")).toHaveLength(2);
    await user.type(field, "eDit  NoTeS");
    const match = screen.getByRole("option");
    expect(match.textContent).toContain("~/Release notes");
    expect(match.textContent).toContain("Editor");
    await user.keyboard("{ArrowDown}");
    expect(field.getAttribute("aria-activedescendant")).toBe(match.id);
    await user.keyboard("{Enter}");
    expect(document.activeElement).toBe(field);
    expect(field).toHaveProperty("value", "/work/Release notes");
    expect(create).not.toHaveBeenCalled();
    await user.keyboard("{End}/draft{Enter}");
    expect(create).toHaveBeenCalledExactlyOnceWith(local, "/work/Release notes/draft");
  });

  it("fills a remote folder on click and verifies SSH only after Create shell", async () => {
    const { user, create, verify, close } = setup({ folders: recentFolders(), initial_target: remote });
    const field = screen.getByRole("textbox", { name: "Working directory" });
    await user.click(screen.getByRole("option", { name: /Builder/ }));
    expect(document.activeElement).toBe(field);
    expect(field).toHaveProperty("value", "/work/Build  files");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(field.hasAttribute("aria-controls")).toBe(false);
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(verify).not.toHaveBeenCalled();
    expect(create).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Create shell" }));
    await waitFor(() => expect(close).toHaveBeenCalledOnce());
    expect(probeSshHost).toHaveBeenCalledOnce();
    expect(verify).toHaveBeenCalledOnce();
    expect(create).toHaveBeenCalledExactlyOnceWith(remote, "/work/Build  files");
  });

  it.each(["", "~/Release"])("submits an unselected draft %j even with matching suggestions", async (draft) => {
    const { user, create } = setup({ folders: recentFolders(), initial_target: local });
    if (draft) await user.keyboard(draft);
    expect(screen.getByRole("option", { name: /Editor/ })).toBeTruthy();
    await user.keyboard("{Enter}");
    expect(create).toHaveBeenCalledExactlyOnceWith(local, draft || null);
  });

  it("does not submit the text filter if its highlighted folder disappears", async () => {
    const { user, create, props, view } = setup({ folders: recentFolders(), initial_target: local });
    await user.keyboard("notes{ArrowDown}");
    view.rerender(<StrictMode><NewShellFlow {...props} folders={{ sessions: [], shell_states: new Map() }} /></StrictMode>);
    await user.keyboard("{Enter}");
    expect(create).not.toHaveBeenCalled();
    expect(screen.getByLabelText("Working directory")).toHaveProperty("value", "notes");
  });

  it("preserves trailing spaces in selected paths", async () => {
    const folders = recentFolders();
    const shell = folders.shell_states.get(sessionKey(folders.sessions[0]))!;
    shell.cwd = "/work/Release notes ";
    const { user, create } = setup({ folders, initial_target: local });
    await user.click(screen.getByRole("option", { name: /Editor/ }));
    await user.keyboard("{Enter}");
    expect(create).toHaveBeenCalledExactlyOnceWith(local, "/work/Release notes ");
  });

  it("keeps directory drafts separate when going back and switching hosts", async () => {
    const { user, create } = setup({ folders: recentFolders(), initial_target: local });
    const back = () => user.click(screen.getByRole("button", { name: "Change host" }));
    await user.click(screen.getByRole("option", { name: /Editor/ }));
    await back();
    await user.click(screen.getByRole("option", { name: "remote" }));
    expect(screen.getByRole("dialog", { name: "New shell on remote" })).toBeTruthy();
    expect(screen.getByLabelText("Working directory")).toHaveProperty("value", "");
    await user.keyboard("/other folder");
    await back();
    await user.click(screen.getByRole("option", { name: "Local" }));
    expect(screen.getByRole("dialog", { name: "New shell on Local" })).toBeTruthy();
    expect(screen.getByLabelText("Working directory")).toHaveProperty("value", "/work/Release notes");
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(create).not.toHaveBeenCalled();
  });

  it("preserves the host search, keyboard selection and directory draft through Back", async () => {
    const other: ConnectionTarget = { kind: "ssh", host_id: "cache", destination: "remote-cache" };
    const { create, close, user } = setup({ targets: [local, other, remote] });
    await user.keyboard("ReMoTe{ArrowDown}{Enter}");
    await user.type(
      screen.getByLabelText("Working directory"),
      "  /work/my project  ",
    );
    await user.click(screen.getByRole("button", { name: "Change host" }));
    expect(create).not.toHaveBeenCalled();
    const search = screen.getByRole<HTMLInputElement>("combobox", { name: "Filter hosts" });
    expect(document.activeElement).toBe(search);
    expect(search.value).toBe("ReMoTe");
    const selected = screen.getByRole("option", { name: "remote", selected: true });
    expect(search.getAttribute("aria-activedescendant")).toBe(selected.id);
    await user.keyboard("{Enter}");
    expect(
      screen.getByLabelText<HTMLTextAreaElement>("Working directory").value,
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
      expect(close).toHaveBeenCalledExactlyOnceWith("cancelled");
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
      screen.getByLabelText<HTMLTextAreaElement>("Working directory").value,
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
    expect(screen.getByLabelText<HTMLTextAreaElement>("Working directory").value).toBe("/work");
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

  it("keeps the submitted folder tied to its original environment while choosing a method", async () => {
    const { create, verify, close, view, props, user } = setup({
      initial_target: { ...remote, remote_info: remoteInfo }, initial_directory: "/work/project",
      targets: [{ ...remote, remote_info: remoteInfo }], hosts: [{ ...host, remote_info: remoteInfo }],
    });
    await user.keyboard("{Enter}");
    await screen.findByRole("combobox", { name: "Filter connection methods" });

    const replacement = { ...remoteInfo, remote_id: "replacement" };
    view.rerender(<StrictMode><NewShellFlow {...props}
      targets={[{ ...remote, remote_info: replacement }]} hosts={[{ ...host, remote_info: replacement }]}
    /></StrictMode>);
    vi.mocked(probeSshHost).mockResolvedValueOnce(replacement);
    await user.click(screen.getByRole("option", { name: /Home/ }));
    await screen.findByText(/different remote environment/);
    expect(probeSshHost).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ method_id: "home", remote_info: remoteInfo }), expect.any(String), expect.any(Function),
    );
    expect(verify).not.toHaveBeenCalled();
    expect(create).not.toHaveBeenCalled();
    expect(close).not.toHaveBeenCalled();
  });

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
