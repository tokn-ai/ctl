// @vitest-environment jsdom
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { CommandProvider } from "../../features/commands/CommandContext";
import { CommandDispatcher } from "../../features/commands/CommandDispatcher";
import type { TabLaunchSource } from "../../features/commands/terminalCommands";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import { detectShortcutPlatform, formatKeybinding } from "../../features/commands/keybindings";
import { translate } from "../../features/i18n/messages";
import type { WorkspaceTabSummary } from "../../features/workspace/workspaceTabs";
import { TabLaunchMenu } from "./TabLaunchMenu";

afterEach(cleanup);

const entries = [
  { id: COMMAND_IDS.newShell, title: translate("zh-Hans", "command.new_shell") },
  { id: COMMAND_IDS.addExistingSession, title: translate("zh-Hans", "command.add_existing") },
  { id: COMMAND_IDS.reopenClosedTab, title: translate("zh-Hans", "command.reopen_closed_tab") },
];
const shortcut = { code: "KeyJ", primary: true, alt: true };
const item = (title: string) => screen.getByRole<HTMLButtonElement>("menuitem", { name: new RegExp(title) });

function setup(disabled?: string, get_recently_closed?: () => readonly WorkspaceTabSummary[]) {
  const dispatcher = new CommandDispatcher();
  const commands = entries.map((entry) => ({ ...entry, category: "Test", enabled: entry.id !== disabled, run: vi.fn() }));
  dispatcher.update(commands, true, vi.fn());
  const execute = vi.spyOn(dispatcher, "execute");
  const keybinding = (id: string) => id === COMMAND_IDS.newShell || id === COMMAND_IDS.reopenClosedTab ? shortcut : undefined;
  render(<CommandProvider value={{ dispatcher, keybinding }}>
    <TabLaunchMenu launch_source={{ kind: "empty" }} get_recently_closed={get_recently_closed} />
    <button>Outside</button>
  </CommandProvider>);
  const trigger = screen.getByRole("button", { name: "More tab options" });
  return { trigger, user: userEvent.setup(), dispatcher, execute, commands };
}

const history: readonly WorkspaceTabSummary[] = [
  { tab_key: "session-a", kind: "ssh", name: "Server", host: "Development", directory: "~/api", pinned: false },
  { tab_key: "session-b", kind: "ssh", name: "Server", host: "Staging", directory: "~/staging", pinned: true },
  { tab_key: "task-a", kind: "task", name: "Build", host: "Local", pinned: false },
];

it("loads the list only on open and assigns the shortcut only to the newest item", async () => {
  const read = vi.fn(() => history);
  const { trigger, user, execute } = setup(undefined, read);
  expect(read).not.toHaveBeenCalled();
  trigger.focus();
  await user.keyboard("{ArrowUp}");
  const group = within(screen.getByRole("group", { name: "Recently closed" }));
  const [first, middle, last] = group.getAllByRole("menuitem");
  expect(document.activeElement).toBe(last);
  expect(last.getAttribute("aria-description")).toMatch(/task/i);
  expect(middle.getAttribute("aria-description")).toMatch(/Pinned.*~\/staging/);
  expect(group.getAllByText(formatKeybinding(shortcut, detectShortcutPlatform()))).toHaveLength(1);
  expect(first.querySelector("kbd")).toBeTruthy();
  await user.keyboard("{Enter}");
  expect(execute).toHaveBeenCalledExactlyOnceWith(COMMAND_IDS.reopenClosedTab, { tab_key: "task-a" });
  expect(screen.queryByRole("menu")).toBeNull();
  expect(read).toHaveBeenCalledOnce();
});

it("holds row positions while the menu is open and skips a stale target without substituting another", async () => {
  let choices = history;
  const { trigger, user, commands, dispatcher, execute } = setup(undefined, () => choices);
  await user.click(trigger);
  const stale = item("Server.*Staging");
  choices = [history[0], history[2]];
  const [first, second, reopen] = commands;
  act(() => dispatcher.update([first, second, {
    ...reopen, isEnabled: ({ tab_key }) => tab_key !== "session-b",
  }], true, vi.fn()));
  expect(item("Server.*Staging")).toBe(stale);
  expect(stale.disabled).toBe(true);
  await user.click(stale);
  expect(execute).not.toHaveBeenCalled();
  await user.keyboard("{End}{ArrowUp}");
  expect(document.activeElement).toBe(item("Server.*Development"));
  await user.keyboard("{Escape}");
  await user.click(trigger);
  expect(screen.queryByRole("menuitem", { name: /Staging/ })).toBeNull();
  await user.click(item("Server.*Development"));
  expect(execute).toHaveBeenCalledExactlyOnceWith(COMMAND_IDS.reopenClosedTab, { tab_key: "session-a" });
});

it("targets the named tab even for a single undo action", async () => {
  const { trigger, user, execute } = setup(undefined, () => [history[0]]);
  await user.click(trigger);
  expect(screen.queryByRole("group")).toBeNull();
  const undo = item(entries[2].title);
  expect(undo.textContent).toContain("Server · Development");
  await user.click(undo);
  expect(execute).toHaveBeenCalledExactlyOnceWith(COMMAND_IDS.reopenClosedTab, { tab_key: "session-a" });
});

it("sends every launch through New Tab and displays its configured shortcut", async () => {
  const user = userEvent.setup();
  const dispatcher = new CommandDispatcher();
  const tab = { id: COMMAND_IDS.newTab, title: "New Tab", category: "Test", enabled: true, run: vi.fn() };
  dispatcher.update([tab], true, vi.fn());
  const launch = (source: TabLaunchSource | null) => (
    <CommandProvider value={{ dispatcher, keybinding: (id) => id === COMMAND_IDS.newTab ? shortcut : undefined }}>
      <TabLaunchMenu launch_source={source} />
    </CommandProvider>
  );
  const { rerender } = render(launch({ kind: "empty" }));
  const plus = screen.getByRole<HTMLButtonElement>("button", { name: "New shell" });
  const keys = formatKeybinding(shortcut, detectShortcutPlatform());
  expect(plus.title).toContain("New shell — Choose a host");
  expect(plus.title).toContain(keys);
  expect(plus.getAttribute("aria-haspopup")).toBe("dialog");
  act(() => dispatcher.update([tab], false, vi.fn()));
  expect(plus.disabled).toBe(true);
  act(() => dispatcher.update([tab], true, vi.fn()));
  await user.click(plus);
  expect(tab.run).toHaveBeenCalledOnce();

  rerender(launch({ kind: "host", origin: "live", tab_key: "build", host: "Development" }));
  expect(screen.getByRole("button", { name: "New shell on Development…" })).toBe(plus);
  expect(plus.getAttribute("aria-haspopup")).toBe("dialog");
  plus.focus();
  await user.keyboard("{Enter}");
  expect(document.activeElement).toBe(plus);
  expect(tab.run).toHaveBeenCalledTimes(2);

  rerender(launch({ kind: "folder", origin: "saved", display: "~/project", session_key: "saved", host: "Development" }));
  expect(screen.getByRole("button", { name: "New shell in saved folder…" })).toBe(plus);
  expect(plus.getAttribute("aria-description")).toBe("Development · ~/project");
  expect(plus.getAttribute("aria-haspopup")).toBe("dialog");
  await user.click(plus);
  expect(tab.run).toHaveBeenCalledTimes(3);

  rerender(launch({ kind: "host", origin: "saved", tab_key: "saved", host: "Development" }));
  expect(screen.getByRole("button", { name: "New shell on Development…" })).toBe(plus);
  expect(plus.getAttribute("aria-haspopup")).toBe("dialog");
  expect(plus.hasAttribute("aria-description")).toBe(false);
  expect(plus.title).not.toContain("~/project");

  act(() => dispatcher.update([{ ...tab, enabled: false }], true, vi.fn()));
  rerender(launch(null));
  expect(screen.getByRole("button", { name: "New tab in current folder" })).toBe(plus);
  expect(plus.hasAttribute("aria-haspopup")).toBe(false);
  expect(plus.disabled).toBe(true);
  await user.click(plus);
  expect(tab.run).toHaveBeenCalledTimes(3);
  rerender(launch({ kind: "current", display: "~/project" }));
  act(() => dispatcher.update([tab], true, vi.fn()));
  expect(plus.title).toContain("~/project");
  expect(plus.title).toContain(keys);
  await user.click(plus);
  expect(tab.run).toHaveBeenCalledTimes(4);
});

it("uses command titles and shortcuts, skips disabled actions and returns focus on Escape", async () => {
  const { user, trigger, execute } = setup(COMMAND_IDS.addExistingSession);
  trigger.focus();
  await user.keyboard("{ArrowDown}");
  expect(screen.getByRole("menu", { name: "More tab options" })).toBeTruthy();
  const [first, disabled, last] = entries.map(({ title }) => item(title));
  expect(first.textContent).toContain(formatKeybinding(shortcut, detectShortcutPlatform()));
  expect(disabled.disabled).toBe(true);
  expect(document.activeElement).toBe(first);
  await user.keyboard("{ArrowDown}");
  expect(document.activeElement).toBe(last);
  await user.keyboard("{ArrowUp}");
  expect(document.activeElement).toBe(first);
  await user.keyboard("{End}");
  expect(document.activeElement).toBe(last);
  await user.keyboard("{Home}");
  expect(document.activeElement).toBe(first);
  await user.keyboard("{Escape}");
  expect(screen.queryByRole("menu")).toBeNull();
  expect(document.activeElement).toBe(trigger);
  expect(execute).not.toHaveBeenCalled();
});

it.each(entries)("dispatches $id once and dismisses the menu", async ({ id, title }) => {
  const { user, trigger, execute, commands } = setup();
  await user.click(trigger);
  if (id === COMMAND_IDS.newShell) await user.keyboard("{Home}{Enter}");
  else await user.click(item(title));
  expect(execute).toHaveBeenCalledOnce();
  expect(execute.mock.calls[0][0]).toBe(id);
  expect(commands.find((command) => command.id === id)!.run).toHaveBeenCalledOnce();
  expect(screen.queryByRole("menu")).toBeNull();
});

it("updates a busy command in the open menu and skips it until completion", async () => {
  const { user, trigger, dispatcher, commands } = setup();
  const [first, middle, last] = commands;
  let finish!: () => void;
  last.run.mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }));
  act(() => { dispatcher.execute(last.id); });
  trigger.focus();
  await user.keyboard("{ArrowUp}");
  expect(item(last.title).disabled).toBe(true);
  expect(document.activeElement).toBe(item(middle.title));
  await user.keyboard("{Home}{End}");
  expect(document.activeElement).toBe(item(middle.title));
  await act(async () => finish());
  await waitFor(() => expect(item(last.title).disabled).toBe(false));
  await user.keyboard("{End}");
  expect(document.activeElement).toBe(item(last.title));
  expect(first.run).not.toHaveBeenCalled();
  expect(last.run).toHaveBeenCalledOnce();
});

it("closes on a second click or Shift+Tab and keeps the trigger in the tab order", async () => {
  const { user, trigger, execute } = setup();
  await user.click(trigger);
  await user.click(trigger);
  expect(screen.queryByRole("menu")).toBeNull();
  await user.click(trigger);
  await user.tab({ shift: true });
  expect(screen.queryByRole("menu")).toBeNull();
  expect(document.activeElement).toBe(trigger);
  expect(execute).not.toHaveBeenCalled();
});

it("dismisses on an outside pointer without taking focus back or dispatching", async () => {
  const { user, trigger, execute } = setup();
  await user.click(trigger);
  expect(screen.getByRole("menu")).toBeTruthy();
  const outside = screen.getByRole("button", { name: "Outside" });
  await user.click(outside);
  expect(screen.queryByRole("menu")).toBeNull();
  expect(document.activeElement).toBe(outside);
  expect(execute).not.toHaveBeenCalled();
});
