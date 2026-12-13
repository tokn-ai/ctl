// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { NotificationBell, Notifications } from "./Notifications";
import { NotificationStore } from "../../features/notifications/NotificationStore";
import { CommandProvider } from "../../features/commands/CommandContext";
import { CommandDispatcher } from "../../features/commands/CommandDispatcher";
import { QUICK_INPUT_IDS } from "../../features/commands/commandIds";
import type { NotificationSeverity } from "../../lib/types";

afterEach(() => { cleanup(); vi.useRealTimers(); });

function setup(severity: NotificationSeverity = "error") {
  const store = new NotificationStore();
  const dispatcher = new CommandDispatcher();
  dispatcher.update([], true, vi.fn());
  const view = (blocked = false) => <CommandProvider value={{ dispatcher, keybinding: () => undefined }}>
    <input aria-label="Terminal input" />
    <input aria-label="Task name" />
    <NotificationBell store={store} />
    <Notifications store={store} blocked={blocked} />
  </CommandProvider>;
  const rendered = render(view());
  const terminal = screen.getByRole("textbox", { name: "Terminal input" });
  terminal.focus();
  const report = () => store.report("host", {
    severity, title: "Connection", message: "Host status", source: "workstation",
    actions: [{ label: "Retry", command_id: "retry" }],
  });
  act(report);
  return { store, dispatcher, terminal, report, rendered, view };
}

describe("notifications", () => {
  it.each(["Hide", "Dismiss"])("keeps typing in place when clicking %s on a toast", async (action) => {
    const user = userEvent.setup();
    const { terminal } = setup();
    await user.click(screen.getByRole("button", { name: `${action} Connection notification` }));
    expect(document.activeElement).toBe(terminal);
    expect(screen.queryByRole("article")).toBeNull();
  });

  it("returns pointer-opened notifications to the originating input on bell, Hide, and Escape", async () => {
    const user = userEvent.setup();
    const { terminal, dispatcher } = setup();
    const bell = screen.getByRole("button", { name: /Notifications/ });
    await user.click(bell);
    expect(document.activeElement).toBe(screen.getByRole("region"));
    await user.click(bell);
    expect(screen.queryByRole("region")).toBeNull();
    expect(document.activeElement).toBe(terminal);
    await user.click(bell);
    await user.click(screen.getByRole("button", { name: "Hide notification center" }));
    expect(document.activeElement).toBe(terminal);
    const field = screen.getByRole("textbox", { name: "Task name" });
    field.focus();
    await user.click(bell);
    act(() => { dispatcher.execute(QUICK_INPUT_IDS.cancel); });
    expect(document.activeElement).toBe(field);
  });

  it("dismisses on outside pointer or focus without taking focus back from the destination", async () => {
    const user = userEvent.setup();
    const { terminal, dispatcher } = setup();
    const field = screen.getByRole("textbox", { name: "Task name" });
    const bell = screen.getByRole("button", { name: /Notifications/ });
    const restored = vi.fn();
    terminal.addEventListener("focus", restored);
    await user.click(bell);
    expect(fireEvent.pointerDown(field)).toBe(true);
    expect(screen.queryByRole("region")).toBeNull();
    expect(dispatcher.canExecute(QUICK_INPUT_IDS.cancel)).toBe(false);
    expect(restored).not.toHaveBeenCalled();
    terminal.focus();
    await user.click(bell);
    act(() => field.focus());
    expect(screen.queryByRole("region")).toBeNull();
    expect(document.activeElement).toBe(field);
  });

  it("traverses enabled controls by keyboard and keeps focus in the center after clearing", async () => {
    const user = userEvent.setup();
    const { dispatcher } = setup();
    const bell = screen.getByRole("button", { name: /Notifications/ });
    bell.focus();
    await user.keyboard("{Enter}");
    const center = screen.getByRole("region");
    const clear = within(center).getByRole("button", { name: "Dismiss all notifications" });
    const hide = within(center).getByRole("button", { name: "Hide notification center" });
    expect(fireEvent.keyDown(center, { key: "Tab", ctrlKey: true })).toBe(true);
    expect(fireEvent.keyDown(center, { key: "Tab" })).toBe(false);
    expect(document.activeElement).toBe(clear);
    await user.tab();
    expect(document.activeElement).toBe(hide);
    await user.tab({ shift: true });
    await user.keyboard("{Enter}");
    expect(document.activeElement).toBe(center);
    await user.tab();
    expect(document.activeElement).toBe(hide);
    expect(fireEvent.keyDown(hide, { key: "Tab" })).toBe(true);
    act(() => { dispatcher.execute(QUICK_INPUT_IDS.cancel); });
    expect(document.activeElement).toBe(bell);
  });

  it("lets a notification action direct focus outside the center", async () => {
    const user = userEvent.setup();
    const { dispatcher } = setup();
    const field = screen.getByRole("textbox", { name: "Task name" });
    const run = vi.fn(() => field.focus());
    act(() => dispatcher.update([{ id: "retry", title: "Retry", category: "Test", enabled: true, run }], true, vi.fn()));
    await user.click(screen.getByRole("button", { name: /Notifications/ }));
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(run).toHaveBeenCalledOnce();
    expect(screen.queryByRole("region")).toBeNull();
    expect(document.activeElement).toBe(field);
  });

  it("does not steal focus, hides cards for review, and dismisses them from history", () => {
    const { store, terminal, report } = setup();
    expect(document.activeElement).toBe(terminal);
    fireEvent.click(screen.getByRole("button", { name: "Hide Connection notification" }));
    expect(screen.queryByRole("article")).toBeNull();
    const bell = screen.getByRole("button", { name: "Notifications, 1 unread" });
    bell.focus();
    fireEvent.click(bell);
    const center = screen.getByRole("region", { name: "Notification center" });
    expect(document.activeElement).toBe(center);
    expect(within(center).getByText("Host status")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Notifications" })).toBeTruthy();
    const dismiss = within(center).getByRole("button", { name: "Dismiss Connection notification" });
    dismiss.focus();
    fireEvent.click(dismiss);
    expect(document.activeElement).toBe(center);
    expect(screen.getByText("No notifications")).toBeTruthy();
    act(report);
    expect(store.snapshot().entries).toHaveLength(0);
    fireEvent.click(screen.getByRole("button", { name: "Hide notification center" }));
    expect(document.activeElement).toBe(bell);
  });

  it("closes the center on Escape and keeps other app commands available", () => {
    const { store, dispatcher, terminal } = setup();
    const run = vi.fn();
    act(() => dispatcher.update([{ id: "other", title: "Other", category: "Test", enabled: true, run }], true, vi.fn()));
    act(() => store.setCenterOpen(true));
    expect(dispatcher.canExecute("other")).toBe(true);
    act(() => { dispatcher.execute(QUICK_INPUT_IDS.cancel); });
    expect(screen.queryByRole("region")).toBeNull();
    expect(document.activeElement).toBe(terminal);
  });

  it("auto-hides informational cards after eight seconds of visible, unfocused time", () => {
    vi.useFakeTimers();
    const { store } = setup("info");
    act(() => vi.advanceTimersByTime(4000));
    fireEvent.mouseEnter(screen.getByRole("article"));
    act(() => vi.advanceTimersByTime(20000));
    expect(screen.getByRole("article")).toBeTruthy();
    fireEvent.mouseLeave(screen.getByRole("article"));
    const hide = screen.getByRole("button", { name: "Hide Connection notification" });
    act(() => hide.focus());
    act(() => vi.advanceTimersByTime(20000));
    expect(screen.getByRole("article")).toBeTruthy();
    act(() => hide.blur());
    act(() => vi.advanceTimersByTime(3999));
    expect(screen.getByRole("article")).toBeTruthy();
    act(() => vi.advanceTimersByTime(1));
    expect(screen.queryByRole("article")).toBeNull();
    expect(store.snapshot().entries).toMatchObject([{ toast_visible: false, read: false }]);
  });

  it("keeps error cards until hidden or dismissed and preserves keyboard focus on close", () => {
    vi.useFakeTimers();
    const { store } = setup();
    act(() => vi.advanceTimersByTime(60000));
    const dismiss = screen.getByRole("button", { name: "Dismiss Connection notification" });
    act(() => dismiss.focus());
    fireEvent.click(dismiss);
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Notifications" }));
    expect(store.snapshot().entries).toHaveLength(0);
  });

  it("hides a recovered error card and labels its retained history as resolved", () => {
    const { store } = setup();
    act(() => store.resolve("host"));
    expect(screen.queryByRole("article")).toBeNull();
    act(() => store.setCenterOpen(true));
    const history = screen.getByRole("region", { name: "Notification center" });
    expect(within(history).getByText("Host status")).toBeTruthy();
    expect(within(history).getByText("Resolved")).toBeTruthy();
    expect(within(history).queryByRole("button", { name: "Retry" })).toBeNull();
  });

  it("uses current command availability and hides accepted actions without deleting history", () => {
    const { store, dispatcher } = setup();
    expect((screen.getByRole("button", { name: "Retry" }) as HTMLButtonElement).disabled).toBe(true);
    const run = vi.fn();
    act(() => dispatcher.update([{ id: "retry", title: "Retry", category: "Test", enabled: true, run }], true, vi.fn()));
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(run).toHaveBeenCalledOnce();
    expect(store.snapshot().entries).toMatchObject([{ toast_visible: false }]);
    act(() => store.setCenterOpen(true));
    act(() => dispatcher.update([], true, vi.fn()));
    expect((screen.getByRole("button", { name: "Retry" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("gets out of the way of modal dialogs without dropping history", () => {
    const { store, rendered, view } = setup();
    act(() => store.setCenterOpen(true));
    rendered.rerender(view(true));
    expect(screen.queryByRole("region")).toBeNull();
    expect(store.snapshot().center_open).toBe(false);
    expect(store.snapshot().entries).toHaveLength(1);
    rendered.rerender(view());
    fireEvent.click(screen.getByRole("button", { name: "Notifications" }));
    fireEvent.click(screen.getByRole("button", { name: "Dismiss all notifications" }));
    expect(screen.getByText("No notifications")).toBeTruthy();
  });
});
