// @vitest-environment jsdom
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { createPortal } from "react-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LocaleProvider } from "../i18n/LocaleContext";
import { message } from "../i18n/messages";
import { CommandBindings } from "./CommandBindings";
import { CommandProvider } from "./CommandContext";
import { CommandDispatcher } from "./CommandDispatcher";
import { COMMAND_IDS } from "./commandIds";
import { defaultKeybindings } from "./keymap";
import { QuickInput } from "../../components/commands/QuickInput";
import { ActionMenu } from "../../components/ui/ActionMenu";
import { NotificationProvider } from "../notifications/NotificationContext";
import { NotificationStore } from "../notifications/NotificationStore";

const api = vi.hoisted(() => ({
  sync: vi.fn(),
  listener: null as ((event: { payload: string }) => void) | null,
}));
vi.mock("../../lib/tauri", () => ({ syncCommandMenu: api.sync }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (_name: string, listener: typeof api.listener) => {
    api.listener = listener;
    return () => {
      api.listener = null;
    };
  }),
}));

beforeEach(() => {
  vi.clearAllMocks();
  api.sync.mockResolvedValue({ rejected: [] });
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
});
afterEach(() => {
  cleanup();
  localStorage.removeItem("ctmux.desktop.language");
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("native and webview command adapters", () => {
  it("enables native Close tab for a background row's portaled menu when the active tab cannot close", async () => {
    const dispatcher = new CommandDispatcher();
    const id = COMMAND_IDS.disconnect;
    const close = vi.fn();
    dispatcher.update([{
      id, title: "Close tab", category: "Session", enabled: false,
      isEnabled: ({ tab_key }) => tab_key === "background", run: close,
    }], true, vi.fn());
    const bindings = defaultKeybindings("macos");
    const trigger = render(<div data-close-tab-key="background"><button>Row actions</button></div>).getByRole("button");
    render(
      <CommandProvider value={{ dispatcher, keybinding: (command) => bindings.get(command) }}>
        <CommandBindings platform="macos" />
        {createPortal(<ActionMenu label="Row actions" trigger={trigger} on_close={vi.fn()}
          actions={[{ title: "Pin tab", run: vi.fn() }]} />, document.body)}
      </CommandProvider>,
    );
    const item = screen.getByRole("menuitem");
    expect(document.activeElement).toBe(item);
    await waitFor(() => expect(api.sync).toHaveBeenLastCalledWith([
      expect.objectContaining({ command_id: id, enabled: true, keybinding: bindings.get(id) }),
    ], expect.anything()));
    fireEvent.keyDown(item, { code: "KeyW", metaKey: true });
    expect(close).not.toHaveBeenCalled();
    act(() => api.listener!({ payload: id }));
    expect(close).toHaveBeenCalledExactlyOnceWith({ tab_key: "background" });
  });

  it("keeps webview Close tab on the focused row and restores the active default outside it", () => {
    const dispatcher = new CommandDispatcher();
    const id = COMMAND_IDS.disconnect;
    const close = vi.fn();
    dispatcher.update([{
      id, title: "Close tab", category: "Session", enabled: true,
      isEnabled: ({ tab_key }) => tab_key !== "unavailable", run: close,
    }], true, vi.fn());
    const bindings = defaultKeybindings("other");
    render(
      <CommandProvider value={{ dispatcher, keybinding: (command) => bindings.get(command) }}>
        <CommandBindings platform="other" />
        <button data-close-tab-key="">No open tab</button>
        <button data-close-tab-key="unavailable">Closing tab</button>
        <button data-close-tab-key="task">Task</button>
        <button>Terminal</button>
      </CommandProvider>,
    );
    function pressClose(label: string) {
      const target = screen.getByText(label);
      act(() => target.focus());
      fireEvent.keyDown(target, { code: "KeyW", ctrlKey: true, shiftKey: true });
    }
    pressClose("No open tab");
    pressClose("Closing tab");
    expect(close).not.toHaveBeenCalled();
    pressClose("Task");
    expect(close).toHaveBeenCalledExactlyOnceWith({ tab_key: "task" });
    pressClose("Terminal");
    expect(close).toHaveBeenNthCalledWith(2, {});
  });

  it.each(["disabled", "removed"])("keeps native Rename scoped to the open menu when its focused action is %s", async (change) => {
    const dispatcher = new CommandDispatcher();
    const id = COMMAND_IDS.renameSession;
    const binding = { code: "KeyR", primary: true };
    const rename = vi.fn();
    let available = true;
    dispatcher.update([{
      id, title: "Rename session", category: "Session", enabled: true,
      isEnabled: ({ session_key }) => session_key !== "background" || available, run: rename,
    }], true, vi.fn());
    const trigger = render(<button data-rename-key="background">Other tab</button>).getByRole("button");
    const close = vi.fn();
    const view = () => (
      <CommandProvider value={{ dispatcher, keybinding: (command) => command === id ? binding : undefined }}>
        <CommandBindings platform="macos" />
        <ActionMenu trigger={trigger} label="Other tab actions" on_close={close} actions={[
          ...(!available && change === "removed" ? [] : [{ title: "Rename", disabled: !available, run: vi.fn() }]),
          { title: "Close tab", run: vi.fn() },
        ]} />
      </CommandProvider>
    );
    const menu = render(view());
    expect(document.activeElement).toBe(screen.getByRole("menuitem", { name: "Rename" }));
    available = false;
    menu.rerender(view());
    expect(document.activeElement).toBe(screen.getByRole("menu"));
    await waitFor(() => expect(api.sync).toHaveBeenLastCalledWith([
      expect.objectContaining({ command_id: id, enabled: false, keybinding: null }),
    ], expect.anything()));
    act(() => api.listener!({ payload: id }));
    expect(rename).not.toHaveBeenCalled();
    expect(close).not.toHaveBeenCalled();
    available = true;
    menu.rerender(view());
    act(() => api.listener!({ payload: id }));
    expect(rename).toHaveBeenCalledExactlyOnceWith({ session_key: "background" });
  });

  it("routes native Rename to the focused session even when the active tab cannot be renamed", async () => {
    const dispatcher = new CommandDispatcher();
    const rename = vi.fn();
    const id = COMMAND_IDS.renameSession;
    const binding = { code: "KeyR", primary: true };
    dispatcher.update([{
      id, title: "Rename session", category: "Session", enabled: false,
      isEnabled: ({ session_key }) => session_key === "saved", run: rename,
    }], true, vi.fn());
    render(
      <CommandProvider value={{ dispatcher, keybinding: (command) => command === id ? binding : undefined }}>
        <CommandBindings platform="macos" />
        <button data-rename-key="saved">Saved</button>
        <button data-rename-key="">Task</button>
      </CommandProvider>,
    );
    const expectBinding = (enabled: boolean) => waitFor(() => expect(api.sync).toHaveBeenLastCalledWith([
      expect.objectContaining({ command_id: id, enabled, keybinding: enabled ? binding : null }),
    ], expect.anything()));
    await expectBinding(false);
    const saved = screen.getByText("Saved");
    act(() => saved.focus());
    await expectBinding(true);
    fireEvent.keyDown(saved, { code: "KeyR", metaKey: true });
    expect(rename).not.toHaveBeenCalled();
    act(() => api.listener!({ payload: id }));
    expect(rename).toHaveBeenCalledExactlyOnceWith({ session_key: "saved" });
    act(() => screen.getByText("Task").focus());
    await expectBinding(false);
    act(() => api.listener!({ payload: id }));
    expect(rename).toHaveBeenCalledOnce();
  });

  it("reports rejected commands while healthy native shortcuts work once, then clears the warning source on recovery", async () => {
    const dispatcher = new CommandDispatcher();
    const notifications = new NotificationStore();
    const report = vi.spyOn(notifications, "report");
    const palette = vi.fn();
    const newTab = vi.fn();
    const commands = [
      { id: COMMAND_IDS.showPalette, title: "Show Command Palette", run: palette },
      { id: COMMAND_IDS.newTab, title: "New Tab in Current Folder", run: newTab },
      { id: COMMAND_IDS.restartTaskDaemon, title: "Restart ctl-taskd", run: vi.fn() },
    ].map((command) => ({ ...command, category: "Test", enabled: true }));
    dispatcher.update(commands, true, vi.fn());
    const bindings = defaultKeybindings("macos");
    api.sync.mockResolvedValue({ rejected: [{
      command_id: COMMAND_IDS.restartTaskDaemon,
      index: 2,
      message: "Invalid native command descriptor.",
    }] });
    render(
      <NotificationProvider store={notifications}>
        <CommandProvider value={{ dispatcher, keybinding: (id) => bindings.get(id) }}>
          <CommandBindings platform="macos" />
        </CommandProvider>
      </NotificationProvider>,
    );
    await waitFor(() => expect(report).toHaveBeenLastCalledWith("native_shortcuts", {
      severity: "warning",
      title: message("native_menu.commands_unavailable"),
      message: message("native_menu.rejected_commands", { detail: message("native_menu.diagnostic_rows", { first: message("native_menu.diagnostic", { command: COMMAND_IDS.restartTaskDaemon, detail: "Invalid native command descriptor." }), second: "", third: "" }), count: 0 }),
      source: message("native_menu.keyboard_shortcuts"),
    }));
    expect(api.sync).toHaveBeenLastCalledWith(expect.arrayContaining([
      expect.objectContaining({ command_id: COMMAND_IDS.showPalette, enabled: true, keybinding: { code: "KeyP", primary: true, shift: true } }),
      expect.objectContaining({ command_id: COMMAND_IDS.newTab, enabled: true, keybinding: { code: "KeyT", primary: true, shift: false } }),
    ]), expect.objectContaining({ commands: "Commands" }));
    fireEvent.keyDown(window, { code: "KeyP", metaKey: true, shiftKey: true });
    fireEvent.keyDown(window, { code: "KeyT", metaKey: true });
    expect(palette).not.toHaveBeenCalled();
    expect(newTab).not.toHaveBeenCalled();
    act(() => {
      api.listener!({ payload: COMMAND_IDS.showPalette });
      api.listener!({ payload: COMMAND_IDS.newTab });
    });
    expect(palette).toHaveBeenCalledOnce();
    expect(newTab).toHaveBeenCalledOnce();

    api.sync.mockResolvedValue({ rejected: [] });
    act(() => dispatcher.update(commands.map((command) => command.id === COMMAND_IDS.restartTaskDaemon
      ? { ...command, title: "Restart task daemon" } : command), true, vi.fn()));
    await waitFor(() => expect(report).toHaveBeenLastCalledWith("native_shortcuts", null));
  });

  it("reports whole-menu failures as errors without activating duplicate webview handling", async () => {
    const dispatcher = new CommandDispatcher();
    const notifications = new NotificationStore();
    const report = vi.spyOn(notifications, "report");
    const run = vi.fn();
    dispatcher.update([{ id: COMMAND_IDS.showPalette, title: "Show Command Palette", category: "Test", enabled: true, run }], true, vi.fn());
    const bindings = defaultKeybindings("macos");
    api.sync.mockRejectedValue(new Error("The application menu is unavailable."));
    render(
      <NotificationProvider store={notifications}>
        <CommandProvider value={{ dispatcher, keybinding: (id) => bindings.get(id) }}>
          <CommandBindings platform="macos" />
        </CommandProvider>
      </NotificationProvider>,
    );
    await waitFor(() => expect(report).toHaveBeenLastCalledWith("native_shortcuts", {
      severity: "error",
      title: message("native_menu.native_shortcuts"),
      message: message("native_menu.sync_failed", { detail: "The application menu is unavailable." }),
      source: message("native_menu.keyboard_shortcuts"),
    }));
    fireEvent.keyDown(window, { code: "KeyP", metaKey: true, shiftKey: true });
    expect(run).not.toHaveBeenCalled();
    act(() => api.listener!({ payload: COMMAND_IDS.showPalette }));
    expect(run).toHaveBeenCalledOnce();
  });

  it("updates native labels when another window changes the app language", async () => {
    const dispatcher = new CommandDispatcher();
    const notifications = new NotificationStore();
    const bindings = defaultKeybindings("macos");
    const report = vi.spyOn(notifications, "report");
    const command = { id: COMMAND_IDS.close, title: "Close", category: "Test", enabled: true, run: vi.fn() };
    dispatcher.update([command], true, vi.fn());
    api.sync.mockResolvedValue({ rejected: [{ command_id: command.id, index: 0, message: "Native failure." }] });
    localStorage.setItem("ctmux.desktop.language", "en");
    render(<LocaleProvider><NotificationProvider store={notifications}>
      <CommandProvider value={{ dispatcher, keybinding: (id) => bindings.get(id) }}>
        <CommandBindings platform="macos" />
      </CommandProvider>
    </NotificationProvider></LocaleProvider>);
    await waitFor(() => expect(notifications.snapshot().entries).toHaveLength(1));
    expect(api.sync).toHaveBeenLastCalledWith(expect.any(Array), expect.objectContaining({ about: "About ctmux", edit: "Edit" }));
    const entry = notifications.snapshot().entries[0];
    act(() => notifications.dismiss(entry.id));
    report.mockClear();
    act(() => {
      localStorage.setItem("ctmux.desktop.language", "zh-Hans");
      window.dispatchEvent(new StorageEvent("storage", { key: "ctmux.desktop.language" }));
      dispatcher.update([{ ...command, title: "关闭" }], true, vi.fn());
    });
    await waitFor(() => expect(api.sync).toHaveBeenLastCalledWith([expect.objectContaining({ title: "关闭" })], expect.objectContaining({ about: "关于 ctmux", edit: "编辑" })));
    await waitFor(() => expect(report.mock.calls.length).toBeGreaterThan(1));
    expect(notifications.snapshot().entries).toHaveLength(0);
  });

  it("updates native accelerators from the keymap and never double-dispatches a native key", async () => {
    const dispatcher = new CommandDispatcher();
    const run = vi.fn();
    dispatcher.update(
      [
        {
          id: COMMAND_IDS.close,
          category: "Session",
          title: "Close",
          enabled: true,
          run,
        },
      ],
      true,
      vi.fn(),
    );
    const bindings = new Map(defaultKeybindings("macos"));
    const view = () => (
      <CommandProvider
        value={{ dispatcher, keybinding: (id) => bindings.get(id) }}
      >
        <CommandBindings platform="macos" />
      </CommandProvider>
    );
    const rendered = render(view());
    await waitFor(() =>
      expect(api.sync).toHaveBeenCalledWith([
        expect.objectContaining({
          command_id: COMMAND_IDS.close,
          keybinding: expect.objectContaining({ code: "KeyE" }),
        }),
      ], expect.objectContaining({ commands: "Commands" })),
    );
    fireEvent.keyDown(window, { code: "KeyE", metaKey: true });
    expect(run).not.toHaveBeenCalled();
    act(() => api.listener!({ payload: COMMAND_IDS.close }));
    expect(run).toHaveBeenCalledOnce();
    bindings.set(COMMAND_IDS.close, { code: "KeyY", primary: true });
    rendered.rerender(view());
    await waitFor(() =>
      expect(api.sync).toHaveBeenLastCalledWith([
        expect.objectContaining({
          keybinding: { code: "KeyY", primary: true },
        }),
      ], expect.objectContaining({ commands: "Commands" })),
    );
    bindings.delete(COMMAND_IDS.close);
    rendered.rerender(view());
    await waitFor(() =>
      expect(api.sync).toHaveBeenLastCalledWith([
        expect.objectContaining({ keybinding: null }),
      ], expect.objectContaining({ commands: "Commands" })),
    );
  });

  it.each([false, true])("keeps Escape in the webview and native close scoped to its own confirmation (partial registration: %s)", async (partial_registration) => {
    if (partial_registration) api.sync.mockResolvedValue({ rejected: [{
      command_id: COMMAND_IDS.newShell,
      index: 1,
      message: "Could not create this menu item.",
    }] });
    const dispatcher = new CommandDispatcher();
    const appRun = vi.fn(),
      confirm = vi.fn(),
      cancel = vi.fn();
    dispatcher.update(
      [COMMAND_IDS.close, COMMAND_IDS.newShell].map((id) => ({
        id,
        title: id,
        category: "Test",
        enabled: true,
        run: appRun,
      })),
      true,
      vi.fn(),
    );
    const bindings = defaultKeybindings("macos");
    render(
      <CommandProvider
        value={{ dispatcher, keybinding: (id) => bindings.get(id) }}
      >
        <CommandBindings platform="macos" />
        <QuickInput
          title="Close session"
          mode={{ kind: "confirm", confirm_label: "Close", destructive: true }}
          confirm_command_id={COMMAND_IDS.close}
          onSubmit={confirm}
          onCancel={cancel}
        />
      </CommandProvider>,
    );
    await waitFor(() => expect(api.sync).toHaveBeenCalled());
    fireEvent.keyDown(screen.getByRole("dialog"), {
      key: "Escape",
      code: "Escape",
    });
    expect(cancel).toHaveBeenCalledOnce();
    act(() => api.listener!({ payload: COMMAND_IDS.newShell }));
    expect(appRun).not.toHaveBeenCalled();
    act(() => api.listener!({ payload: COMMAND_IDS.close }));
    expect(confirm).toHaveBeenCalledExactlyOnceWith("confirm");
    expect(appRun).not.toHaveBeenCalled();
  });
});
