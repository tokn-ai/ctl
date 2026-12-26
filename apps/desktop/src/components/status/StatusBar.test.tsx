// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { createPortal } from "react-dom";
import { afterEach, expect, it, vi } from "vitest";
import { initialAttachmentState } from "../../features/attachment/attachmentState";
import { TerminalStatisticsProvider } from "../../features/statistics/TerminalStatisticsContext";
import type { AttachmentViewState, ShellStateSummary } from "../../lib/types";
import { ControlPopover } from "../ui/ControlPopover";
import { StatusBar } from "./StatusBar";

afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

const shell: ShellStateSummary = {
  shell_type: "zsh", cwd: "/work/Release notes", cwd_display: "~/Release notes",
  prompt_phase: "running", running_command: "  cargo test  --lib  ",
  tui_hint: "inline", revision: "1", observed_sequence: "1",
};

function setup(overrides: Partial<AttachmentViewState> = {}) {
  const user = userEvent.setup();
  const write = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue(undefined);
  const state: AttachmentViewState = {
    ...initialAttachmentState(), phase: "attached", shell_state: shell,
    session: {
      target: { kind: "local" }, session_id: "build", terminal_id: "pane", name: "Build",
      status: "running", next_sequence: "1",
      terminal_size: { columns: 80, rows: 24, pixel_width: null, pixel_height: null },
    },
    ...overrides,
  };
  const { rerender } = render(<StatusBar state={state} />);
  const trigger = screen.getByRole("button", { name: "Session details" });
  const open = async () => {
    await user.click(trigger);
    return within(screen.getByRole("group", { name: "Session details" }));
  };
  return { user, write, state, rerender, trigger, open };
}

it("offers fit for an oversized grid and keeps pointer activation in the terminal", async () => {
  const { state, user, rerender } = setup();
  const toggle = vi.fn();
  const fit = { can_shrink: false, size: 13, clipped: false, enabled: false, toggle, adjust: vi.fn() };
  const action = { name: "Scale to fit window" };
  rerender(<StatusBar state={state} grid_fit={fit} />);
  expect(screen.queryByRole("button", action)).toBeNull();

  const renderGrid = (enabled: boolean) => rerender(<>
    <textarea aria-label="Terminal" />
    <StatusBar state={state} grid_fit={{ ...fit, enabled, can_shrink: true, size: enabled ? 10 : 13 }} />
  </>);
  renderGrid(false);
  const terminal = screen.getByRole("textbox");
  terminal.focus();
  const button = screen.getByRole("button", { ...action, pressed: false });
  expect(button.textContent).toBe("Scale");
  await user.click(button);
  expect(toggle).toHaveBeenCalledOnce();
  expect(document.activeElement).toBe(terminal);
  renderGrid(true);
  expect(screen.getByRole("button", { ...action, pressed: true })).toBe(button);
  expect(button.textContent).toContain("10 px");
  expect(button.title).toContain("Use preferred text size");
  await user.click(button);
  expect(toggle).toHaveBeenCalledTimes(2);
  expect(document.activeElement).toBe(terminal);
  expect(fit.adjust).not.toHaveBeenCalled();
});

it("retains keyboard focus across fit changes until the user leaves the control", async () => {
  const { state, user, rerender } = setup();
  const toggle = vi.fn(), resume = vi.fn();
  const fit = { can_shrink: true, size: 8, clipped: true, enabled: true, toggle, adjust: vi.fn() };
  rerender(<StatusBar state={state} grid_fit={fit} on_resume={resume} />);
  const folder = screen.getByRole("button", { name: "Copy folder path" });
  const button = screen.getByRole("button", { name: "Scale to fit window" });
  expect(button.getAttribute("aria-description")).toContain("Minimum text size reached");
  folder.focus();
  await user.tab();
  expect(document.activeElement).toBe(button);
  await user.keyboard("{Enter}");
  expect(toggle).toHaveBeenCalledOnce();
  rerender(<StatusBar state={state} on_resume={resume}
    grid_fit={{ ...fit, enabled: false, clipped: false, can_shrink: false, size: 13 }} />);
  expect(document.activeElement).toBe(button);
  await user.keyboard("{Escape}");
  expect(resume).toHaveBeenCalledOnce();
  await user.tab({ shift: true });
  expect(document.activeElement).toBe(folder);
  expect(button.isConnected).toBe(false);
});

it("tabs through visible footer controls in both directions and lets focus leave at the ends", async () => {
  const user = userEvent.setup();
  render(<TerminalStatisticsProvider>
    <StatusBar state={{ ...initialAttachmentState(), phase: "attached", shell_state: shell }}>
      <button hidden>Hidden</button>
      <button disabled>Unavailable</button>
      <button>Next</button>
    </StatusBar>
  </TerminalStatisticsProvider>);
  const trigger = screen.getByRole("button", { name: "Terminal statistics" });
  const next = screen.getByText("Next");
  const first = screen.getByRole("button", { name: "Session details" });
  first.focus();
  expect(fireEvent.keyDown(first, { key: "Tab", shiftKey: true })).toBe(true);
  expect(fireEvent.keyDown(first, { key: "Tab", ctrlKey: true })).toBe(true);
  await user.click(trigger);
  const panel = screen.getByRole("group", { name: "Terminal statistics" });
  expect(fireEvent.keyDown(panel, { key: "Tab" })).toBe(false);
  const notes = within(panel).getByRole("button", { name: "How these are measured" });
  expect(document.activeElement).toBe(notes);
  expect(fireEvent.keyDown(notes, { key: "Tab" })).toBe(false);
  expect(document.activeElement).toBe(next);
  expect(trigger.getAttribute("aria-expanded")).toBe("false");
  expect(fireEvent.keyDown(next, { key: "Tab" })).toBe(true);
  expect(fireEvent.keyDown(next, { key: "Tab", shiftKey: true })).toBe(false);
  expect(document.activeElement).toBe(trigger);
});

it("includes portaled pane actions in footer traversal and gives the popover the first Escape", async () => {
  const user = userEvent.setup();
  const resume = vi.fn();
  function Fixture() {
    const [host, setHost] = useState<HTMLDivElement | null>(null);
    return <>
      <StatusBar state={initialAttachmentState()} on_resume={resume}>
        <div ref={setHost} />
        <button>Next</button>
      </StatusBar>
      {host && createPortal(<ControlPopover label="Pane actions" on_pointer_resume={resume}>
        <button>Split</button>
      </ControlPopover>, host)}
    </>;
  }
  render(<Fixture />);
  const trigger = screen.getByRole("button", { name: "Pane actions" });
  trigger.focus();
  expect(fireEvent.keyDown(trigger, { key: "Tab" })).toBe(false);
  expect(document.activeElement).toBe(screen.getByText("Next"));
  await user.tab({ shift: true });
  expect(document.activeElement).toBe(trigger);
  expect(fireEvent.keyDown(trigger, { key: "Tab", shiftKey: true })).toBe(false);
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Session details" }));
  await user.keyboard("{Tab}{Enter}{Escape}");
  expect(document.activeElement).toBe(trigger);
  expect(resume).not.toHaveBeenCalled();
  await user.keyboard("{Escape}");
  expect(resume).toHaveBeenCalledOnce();
  await user.click(trigger);
  await user.keyboard("{Escape}");
  expect(resume).toHaveBeenCalledTimes(2);

  const details = screen.getByRole("button", { name: "Session details" });
  await user.click(details);
  await user.click(trigger);
  expect(details.getAttribute("aria-expanded")).toBe("false");
  expect(document.activeElement).toBe(screen.getByRole("group", { name: "Pane actions" }));
  expect(resume).toHaveBeenCalledTimes(2);
  await user.click(trigger);
  expect(trigger.getAttribute("aria-expanded")).toBe("false");
  expect(resume).toHaveBeenCalledTimes(3);
});

it("resumes only on plain Escape from an available footer control", () => {
  const { state, rerender } = setup();
  const resume = vi.fn();
  const folder = screen.getByRole("button", { name: "Copy folder path" });
  folder.focus();
  expect(fireEvent.keyDown(folder, { key: "Escape" })).toBe(true);
  rerender(<StatusBar state={state} on_resume={resume}>
    <button onKeyDown={(event) => event.preventDefault()}>Handled</button>
    <div role="dialog"><button>Inside dialog</button></div>
  </StatusBar>);
  for (const keys of [
    { altKey: true }, { ctrlKey: true }, { metaKey: true }, { shiftKey: true }, { repeat: true }, { isComposing: true },
  ]) expect(fireEvent.keyDown(folder, { key: "Escape", ...keys })).toBe(true);
  expect(fireEvent.keyDown(screen.getByText("Inside dialog"), { key: "Escape" })).toBe(true);
  fireEvent.keyDown(screen.getByText("Handled"), { key: "Escape" });
  expect(fireEvent.keyDown(document.body, { key: "Escape" })).toBe(true);
  rerender(<StatusBar state={state} on_resume={resume} inert />);
  expect(fireEvent.keyDown(folder, { key: "Escape" })).toBe(true);
  expect(resume).not.toHaveBeenCalled();
  rerender(<StatusBar state={state} on_resume={resume} />);
  expect(fireEvent.keyDown(folder, { key: "Escape" })).toBe(false);
  expect(fireEvent.keyDown(document.body, { key: "Escape", repeat: true })).toBe(false);
  fireEvent.keyUp(window, { key: "Escape" });
  expect(fireEvent.keyDown(document.body, { key: "Escape" })).toBe(true);
  expect(resume).toHaveBeenCalledOnce();
});

it.each(["folder", "pane", "actions"])("dismisses the open folder menu when the %s changes", async (change) => {
  const { user, write, trigger, state, rerender } = setup();
  const action = { title: "Review folder", run: vi.fn() };
  rerender(<StatusBar state={state} folder_actions={[action]} />);
  const button = screen.getByRole("button", { name: "Copy folder path" });
  expect(button.getAttribute("aria-keyshortcuts")).toBe("Shift+F10");
  button.focus();
  await user.keyboard("{Shift>}{F10}{/Shift}");
  expect(document.activeElement).toBe(screen.getByRole("menuitem", { name: action.title }));
  const shell_state = change === "folder" ? { ...shell, cwd: "/other", cwd_display: "~/other" } : shell;
  rerender(<StatusBar state={{ ...state, shell_state }} focused_terminal_id={change === "pane" ? "right" : undefined}
    folder_actions={change === "actions" ? [] : [action]} />);
  expect(screen.queryByRole("menu")).toBeNull();
  expect(document.activeElement).toBe(trigger);
  expect(action.run).not.toHaveBeenCalled();
  expect(write).not.toHaveBeenCalled();
});

it("keeps single-click copy and returns to the folder when dismissing its context menu", async () => {
  const { user, state, trigger, write, rerender } = setup();
  const run = vi.fn();
  rerender(<StatusBar state={state} folder_actions={[{ title: "Review folder", run }]} />);
  const folder = screen.getByRole("button", { name: "Copy folder path" });
  trigger.focus();
  await user.click(folder);
  expect(document.activeElement).toBe(trigger);
  expect(write).toHaveBeenCalledExactlyOnceWith(shell.cwd);
  expect(screen.queryByRole("menu")).toBeNull();
  fireEvent.contextMenu(folder);
  expect(screen.getByRole("menu", { name: "Folder actions" }).id).toBe(folder.getAttribute("aria-controls"));
  await user.keyboard("{Escape}");
  expect(document.activeElement).toBe(folder);
  expect(run).not.toHaveBeenCalled();
  expect(write).toHaveBeenCalledTimes(1);
});

it("keeps Escape available when a window resize closes the footer menu", async () => {
  const { user, state, write, rerender } = setup();
  const resume = vi.fn();
  const run = vi.fn();
  rerender(<StatusBar state={state} on_resume={resume} folder_actions={[{ title: "Review folder", run }]} />);
  const folder = screen.getByRole("button", { name: "Copy folder path" });
  fireEvent.contextMenu(folder);
  fireEvent.resize(window);
  expect(screen.queryByRole("menu")).toBeNull();
  expect(document.activeElement).toBe(folder);
  await user.keyboard("{Escape}");
  expect(resume).toHaveBeenCalledOnce();
  expect(run).not.toHaveBeenCalled();
  expect(write).not.toHaveBeenCalled();
});

it("copies the full folder path from the status bar without moving focus or opening details", async () => {
  const { user, write, trigger } = setup();
  trigger.focus();
  const folder = screen.getByRole("button", { name: /Copy folder path/ });
  expect(folder.textContent).toContain("~/Release notes");
  await user.click(folder);
  expect(write).toHaveBeenCalledExactlyOnceWith(shell.cwd);
  expect(document.activeElement).toBe(trigger);
  expect(screen.queryByRole("group", { name: "Session details" })).toBeNull();
  expect(screen.getByText(/Copied/)).toBeTruthy();
});

it("uses the focused split's path for keyboard copy and ignores a late result from the previous folder", async () => {
  const { user, write, state, rerender, trigger } = setup();
  let finish!: () => void;
  write.mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }));
  await user.click(screen.getByRole("button", { name: /Copy folder path/ }));
  const secondary = {
    phase: "attached", history_gap: false, history_loading: false,
    input_lease: { held: true, owned_by_client: false }, size: null,
  } as const;
  const focused = { ...state, shell_state: { ...shell, cwd: "/work/tests", cwd_display: "~/tests" } };
  rerender(<StatusBar state={focused} secondary={secondary} focus_session_name="Build" />);
  await act(async () => finish());
  expect(screen.queryByText(/Copied/)).toBeNull();
  const folder = screen.getByRole("button", { name: /Copy folder path/ });
  expect(folder.textContent).toContain("~/tests");
  folder.focus();
  await user.keyboard("{Enter}");
  expect(write.mock.calls).toEqual([[shell.cwd], ["/work/tests"]]);
  expect(document.activeElement).toBe(folder);
  expect(screen.getByText(/Copied/)).toBeTruthy();
  const resume = vi.fn();
  rerender(<StatusBar state={focused} secondary={{ ...secondary, phase: "disconnected" }} on_resume={resume} />);
  expect(screen.queryByRole("button", { name: /Copy folder path/ })).toBeNull();
  expect(screen.queryByText(/Copied/)).toBeNull();
  expect(document.activeElement).toBe(trigger);
  expect(trigger.getAttribute("aria-expanded")).toBe("false");
  await user.keyboard("{Escape}");
  expect(resume).toHaveBeenCalledOnce();
});

it.each(["display only", "unknown", "another pane"])("keeps keyboard navigation in the footer when the focused folder changes to %s", async (change) => {
  const { user, state, trigger, rerender, write } = setup();
  const folder = screen.getByRole("button", { name: "Copy folder path" });
  folder.focus();
  const shell_state = change === "display only" ? { ...shell, cwd: null } : change === "unknown" ? null : shell;
  rerender(<StatusBar state={{ ...state, shell_state }} focused_terminal_id={change === "another pane" ? "right" : undefined}>
    <button>Next</button>
  </StatusBar>);
  expect(document.activeElement).toBe(trigger);
  await user.tab();
  expect(document.activeElement).toBe(change === "another pane"
    ? screen.getByRole("button", { name: "Copy folder path" }) : screen.getByText("Next"));
  expect(write).not.toHaveBeenCalled();
});

it.each(["inert", "hidden", "elsewhere", "blurred"])("does not reclaim a lost folder when focus is %s", (change) => {
  const { state, rerender } = setup();
  const terminal = render(<textarea aria-label="Terminal" />).getByRole("textbox");
  const folder = screen.getByRole("button", { name: "Copy folder path" });
  folder.focus();
  if (change === "hidden") screen.getByRole("contentinfo").hidden = true;
  if (change === "elsewhere") terminal.focus();
  if (change === "blurred") folder.blur();
  const empty = { ...state, shell_state: null };
  rerender(<StatusBar state={empty} inert={change === "inert"} />);
  expect(document.activeElement).toBe(change === "elsewhere" ? terminal : document.body);
  screen.getByRole("contentinfo", { hidden: true }).hidden = false;
  rerender(<StatusBar state={empty} />);
  expect(document.activeElement).toBe(change === "elsewhere" ? terminal : document.body);
});

it("keeps copy confirmation in the pane that requested it even when the next pane shares its path", async () => {
  const { user, write, state, rerender } = setup();
  let finish!: () => void;
  write.mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }));
  rerender(<StatusBar state={state} focused_terminal_id="left" />);
  await user.click(screen.getByRole("button", { name: "Copy folder path" }));
  rerender(<StatusBar state={state} focused_terminal_id="right" />);
  await act(async () => finish());
  expect(screen.queryByText("Copied")).toBeNull();
  expect(write).toHaveBeenCalledExactlyOnceWith(shell.cwd);
});

it("announces a menu copy without claiming the active pane was copied", () => {
  const { state, rerender } = setup();
  const folder = screen.getByRole("button", { name: "Copy folder path" });
  const status = within(screen.getByLabelText("Workspace status"));
  for (const [result, message] of [
    ["status.copied", "Folder path copied"],
    ["status.copy_failed", "Could not copy folder path"],
    ["session.clipboard_unavailable", "Clipboard access is unavailable."],
  ] as const) {
    rerender(<StatusBar state={state} folder_copy_result={result} />);
    expect(status.getByText(message).getAttribute("aria-live")).toBe("polite");
    expect(screen.getByRole("button", { name: "Copy folder path" })).toBe(folder);
    expect(folder.textContent).toBe("~/Release notes");
  }
  rerender(<StatusBar state={state} />);
  expect(status.queryByText(/unavailable/)).toBeNull();
});

it("reports clipboard failures directly in the status bar", async () => {
  const { user, write } = setup();
  const folder = screen.getByRole("button", { name: /Copy folder path/ });
  write.mockRejectedValueOnce(new Error("Denied"));
  await user.click(folder);
  expect(screen.getByText(/Could not copy/)).toBeTruthy();
  vi.stubGlobal("navigator", { clipboard: undefined });
  await user.click(folder);
  expect(screen.getByText(/unavailable/i)).toBeTruthy();
  expect(write).toHaveBeenCalledOnce();
});

it("shows the display folder and copies the exact path and command only on request", async () => {
  const { user, write, trigger, open } = setup();
  const details = await open();
  expect(details.getByText("~/Release notes")).toBeTruthy();
  expect(details.getByText(/cargo test --lib/)).toBeTruthy();
  expect(write).not.toHaveBeenCalled();
  await user.click(details.getByRole("button", { name: "Copy folder path" }));
  expect(write).toHaveBeenCalledExactlyOnceWith(shell.cwd);
  expect(details.getByRole("status").textContent).toContain("Copied");
  await user.click(details.getByRole("button", { name: "Copy command" }));
  expect(write.mock.calls).toEqual([[shell.cwd], [shell.running_command]]);
  await user.keyboard("{Escape}");
  expect(screen.queryByRole("group", { name: "Session details" })).toBeNull();
  expect(document.activeElement).toBe(trigger);
});

it("hides commands while editing and never offers a display-only folder for copying", async () => {
  const { open } = setup({ shell_state: { ...shell, prompt_phase: "editing", cwd: null } });
  expect(screen.getByTitle("~/Release notes")).toBeTruthy();
  expect(screen.queryByRole("button", { name: /Copy folder path/ })).toBeNull();
  const details = await open();
  expect(details.queryByText(/cargo test/)).toBeNull();
  expect(details.queryByRole("button", { name: "Copy command" })).toBeNull();
  expect(details.queryByRole("button", { name: "Copy folder path" })).toBeNull();
});

it("shows the retained scrollback limit in session details without a status warning", async () => {
  const { open } = setup({ phase: "attached", history_limited: true });
  expect(screen.queryByText(/history gap/i)).toBeNull();
  expect(screen.queryByText("Older lines unavailable")).toBeNull();
  const details = await open();
  expect(details.getByText("Scrollback")).toBeTruthy();
  expect(details.getByText("Older lines unavailable")).toBeTruthy();
});

it("keeps recovery warnings visible and hides the last command after disconnection", async () => {
  const { open } = setup({ phase: "disconnected", history_gap: true });
  const warnings = screen.getByRole("status");
  const details = await open();
  expect(within(warnings).getByText("disconnected")).toBeTruthy();
  expect(within(warnings).getByText("history gap")).toBeTruthy();
  expect(details.queryByText(/cargo test/)).toBeNull();
  expect(details.queryByRole("button", { name: "Copy command" })).toBeNull();
});

it("keeps the last folder copyable after exit without reporting a running command", async () => {
  const { user, write, open, trigger } = setup({ phase: "ended" });
  expect(trigger.querySelector(".connection-dot.ended")).toBeTruthy();
  const last = "Copy last known folder path";
  await user.click(screen.getByRole("button", { name: last }));
  expect(write).toHaveBeenCalledExactlyOnceWith(shell.cwd);
  const details = await open();
  expect(details.getByText("Last known folder")).toBeTruthy();
  expect(details.queryByText("Last known")).toBeNull();
  expect(details.getByText("The process in this pane has exited.")).toBeTruthy();
  expect(details.queryByRole("button", { name: "Copy command" })).toBeNull();
  await user.click(details.getByRole("button", { name: last }));
  expect(write).toHaveBeenCalledTimes(2);
});

it.each(["disconnected", "error"] as const)("keeps a missing session's last folder and reason when the transport reports %s", async (phase) => {
  const { user, write, trigger, open } = setup({ phase, error_code: "session_not_found" });
  expect(trigger.querySelector(".connection-dot.missing")).toBeTruthy();
  const last = "Copy last known folder path";
  await user.click(screen.getByRole("button", { name: last }));
  expect(write).toHaveBeenCalledExactlyOnceWith(shell.cwd);
  const details = await open();
  expect(details.getByText("Session no longer exists")).toBeTruthy();
  expect(details.getByText("Last known folder")).toBeTruthy();
  expect(details.getByRole("button", { name: last })).toBeTruthy();
  expect(details.queryByText("Last known")).toBeNull();
  expect(details.queryByText(/attachment|process in this pane|cargo test/i)).toBeNull();
  expect(details.queryByRole("button", { name: "Copy command" })).toBeNull();
});

it("keeps the missing reason and last folder specific to the focused split", async () => {
  const { state, user, write, rerender, trigger, open } = setup();
  const secondary = {
    phase: "ended", missing: true, history_gap: true, history_loading: false,
    input_lease: { held: false, owned_by_client: false }, size: null,
  } as const;
  const focused = { ...state, shell_state: { ...shell, cwd: "/work/build", cwd_display: "~/build" } };
  rerender(<StatusBar state={focused} secondary={secondary} />);
  await user.click(screen.getByRole("button", { name: "Copy last known folder path" }));
  expect(write).toHaveBeenCalledExactlyOnceWith("/work/build");
  const details = await open();
  expect(details.getByText("Terminal no longer exists")).toBeTruthy();
  expect(details.getByText("Some earlier output is unavailable in this view.")).toBeTruthy();
  expect(details.queryByText(/Session no longer exists|process in this pane|Release notes/)).toBeNull();
  rerender(<StatusBar state={{ ...state, shell_state: null }} secondary={secondary} />);
  expect(screen.queryByRole("button", { name: /folder path/ })).toBeNull();
  rerender(<StatusBar state={state} />);
  expect(trigger.querySelector(".connection-dot.attached")).toBeTruthy();
  expect(details.queryByText("Terminal no longer exists")).toBeNull();
  expect(details.getByText("~/Release notes")).toBeTruthy();
});

it("reports denied and unavailable clipboard access inline", async () => {
  const { user, write, open } = setup();
  write.mockRejectedValueOnce(new Error("Denied"));
  const details = await open();
  await user.click(details.getByRole("button", { name: "Copy command" }));
  expect(details.getByRole("status").textContent).toContain("Could not copy");
  vi.stubGlobal("navigator", { clipboard: undefined });
  await user.click(details.getByRole("button", { name: "Copy folder path" }));
  expect(details.getByRole("status").textContent).toMatch(/unavailable/i);
  expect(write).toHaveBeenCalledOnce();
});

it("follows the live pane's size and never substitutes the main terminal's size", () => {
  const { state, rerender } = setup();
  const status = within(screen.getByLabelText("Workspace status"));
  expect(status.getByText("80×24").title).toContain("80 columns");
  const secondary = {
    phase: "attached", history_gap: false, history_loading: false,
    input_lease: { held: true, owned_by_client: false },
    size: { columns: 38, rows: 18, pixel_width: null, pixel_height: null },
  } as const;
  rerender(<StatusBar state={state} secondary={secondary} />);
  expect(status.queryByText("80×24")).toBeNull();
  expect(status.getByText("38×18").title).toContain("18 rows");
  rerender(<StatusBar state={state} secondary={{ ...secondary, size: null }} />);
  expect(status.queryByText(/\d+×\d+/)).toBeNull();
  rerender(<StatusBar state={state} secondary={{ ...secondary, phase: "disconnected" }} />);
  expect(status.queryByText(/\d+×\d+/)).toBeNull();
  rerender(<StatusBar state={{ ...state, session: { ...state.session!, terminal_size_known: false } }} />);
  expect(status.queryByText(/\d+×\d+/)).toBeNull();
});

it("shows the focused pane's live folder with or without Focus Mode and preserves warnings", () => {
  const { state, rerender } = setup();
  const status = within(screen.getByLabelText("Workspace status"));
  expect(status.getByTitle("~/Release notes").textContent).toBe("~/Release notes");
  expect(status.queryByText("Build")).toBeNull();
  rerender(<StatusBar state={state} focus_session_name="Build" />);
  expect(status.getByTitle("~/Release notes").textContent).toBe("~/Release notes");
  const secondary = {
    phase: "attached", history_gap: true, history_loading: false,
    input_lease: { held: true, owned_by_client: false }, size: null,
  } as const;
  const focused = { ...state, shell_state: { ...shell, cwd: "/work/tests", cwd_display: null } };
  rerender(<StatusBar state={focused} secondary={secondary} focus_session_name="Build" />);
  expect(status.queryByTitle("~/Release notes")).toBeNull();
  expect(status.getByTitle("/work/tests").textContent).toBe("/work/tests");
  expect(status.getByText("history gap")).toBeTruthy();
  rerender(<StatusBar state={focused} secondary={{ ...secondary, phase: "disconnected" }} focus_session_name="Build" />);
  expect(status.queryByTitle("/work/tests")).toBeNull();
  expect(status.getByText("disconnected")).toBeTruthy();
  rerender(<StatusBar state={{ ...state, shell_state: null }} focus_session_name="Build" />);
  expect(status.queryByTitle("~/Release notes")).toBeNull();
  expect(status.getByText("Build")).toBeTruthy();
});

it("keeps Escape reachable when the focused command finishes", async () => {
  const { user, write, open, state, rerender, trigger } = setup();
  const details = await open();
  await user.tab();
  await user.tab();
  expect(document.activeElement).toBe(details.getByRole("button", { name: "Copy command" }));
  rerender(<StatusBar state={{ ...state, shell_state: { ...shell, prompt_phase: "at_prompt", running_command: null } }} />);
  expect(document.activeElement).toBe(screen.getByRole("group", { name: "Session details" }));
  await user.keyboard("{Escape}");
  expect(document.activeElement).toBe(trigger);
  expect(write).not.toHaveBeenCalled();
});

it("ignores late copy feedback after the running command changes", async () => {
  const { user, write, open, state, rerender } = setup();
  let finish!: () => void;
  write.mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }));
  const details = await open();
  await user.click(details.getByRole("button", { name: "Copy command" }));
  rerender(<StatusBar state={{ ...state, shell_state: { ...shell, running_command: "cargo check" } }} />);
  await act(async () => finish());
  expect(screen.getByText(/cargo check/)).toBeTruthy();
  expect(screen.queryByText(/Copied/)).toBeNull();
});
