// @vitest-environment jsdom
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { CommandProvider } from "../../features/commands/CommandContext";
import { CommandDispatcher } from "../../features/commands/CommandDispatcher";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import { detectShortcutPlatform, formatKeybinding } from "../../features/commands/keybindings";
import { translate } from "../../features/i18n/messages";
import { TabLaunchMenu } from "./TabLaunchMenu";

afterEach(cleanup);

const entries = [
  { id: COMMAND_IDS.newShell, title: translate("zh-Hans", "command.new_shell") },
  { id: COMMAND_IDS.addExistingSession, title: translate("zh-Hans", "command.add_existing") },
  { id: COMMAND_IDS.reopenClosedTab, title: translate("zh-Hans", "command.reopen_closed_tab") },
];
const shortcut = { code: "KeyJ", primary: true, alt: true };
const item = (title: string) => screen.getByRole<HTMLButtonElement>("menuitem", { name: new RegExp(title) });

function setup(disabled?: string) {
  const dispatcher = new CommandDispatcher();
  const commands = entries.map((entry) => ({ ...entry, category: "Test", enabled: entry.id !== disabled, run: vi.fn() }));
  dispatcher.update(commands, true, vi.fn());
  const execute = vi.spyOn(dispatcher, "execute");
  const keybinding = (id: string) => id === COMMAND_IDS.newShell ? shortcut : undefined;
  render(<CommandProvider value={{ dispatcher, keybinding }}>
    <TabLaunchMenu />
    <button>Outside</button>
  </CommandProvider>);
  const trigger = screen.getByRole("button", { name: "More tab options" });
  return { trigger, user: userEvent.setup(), dispatcher, execute, commands };
}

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
