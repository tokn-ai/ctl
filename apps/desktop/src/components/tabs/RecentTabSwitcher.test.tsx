// @vitest-environment jsdom
import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { RecentTabOption } from "../../features/tabs/recentTabs";
import { RecentTabSwitcher } from "./RecentTabSwitcher";

afterEach(cleanup);

const tabs: readonly RecentTabOption[] = [
  { tab_key: "local:build", kind: "session", title: "Build", host: "Local", directory: "~/src/build", status: "Live" },
  { tab_key: "ssh:staging:build", kind: "session", title: "Build", host: "Staging", directory: "/srv/deploy", status: "Saved", host_color: "#91b7f2" },
  { tab_key: "task:local:release", kind: "task", title: "Release", host: "Local", status: "Running" },
];

function renderSwitcher() {
  const select = vi.fn();
  const dismiss = vi.fn();
  render(<RecentTabSwitcher tabs={tabs} active_key={tabs[0].tab_key} on_select={select} on_dismiss={dismiss} />);
  const dialog = within(screen.getByRole("dialog", { name: "Switch tab" }));
  return { select, dismiss, dialog, search: dialog.getByRole("combobox", { name: "Find a tab" }) };
}

describe("RecentTabSwitcher", () => {
  it("focuses search and accepts the previous tab respecting its host identity", async () => {
    const { select, dismiss, dialog, search } = renderSwitcher();
    expect(document.activeElement).toBe(search);
    const previous = dialog.getByRole("option", { name: /Build Staging Saved \/srv\/deploy/, selected: true });
    expect(search.getAttribute("aria-activedescendant")).toBe(previous.id);
    expect(previous.getAttribute("data-tab-key")).toBe(tabs[1].tab_key);
    const current = dialog.getByRole("option", { name: /Build Local Live/, current: true });
    expect(within(current).getByText("Current tab")).toBeTruthy();

    await userEvent.setup().keyboard("{Enter}");
    expect(select).toHaveBeenCalledExactlyOnceWith(tabs[1].tab_key);
    expect(dismiss).not.toHaveBeenCalled();
  });

  it("filters by title, host and directory and cannot accept an empty result", async () => {
    const { select, dismiss, dialog, search } = renderSwitcher();
    const user = userEvent.setup();
    await user.type(search, "build LOCAL ~/src");
    expect(dialog.getAllByRole("option")).toHaveLength(1);
    expect(dialog.getByRole("option", { selected: true }).getAttribute("data-tab-key")).toBe(tabs[0].tab_key);

    await user.type(search, " /absent{Enter}");
    expect(dialog.queryByRole("option")).toBeNull();
    expect(search.getAttribute("aria-activedescendant")).toBeNull();
    expect(dialog.getByRole("status").textContent).toBe("No matching tabs");
    expect(select).not.toHaveBeenCalled();

    await user.keyboard("{Escape}");
    expect(dismiss).toHaveBeenCalledOnce();
  });

  it("moves the highlight with the arrow keys while retaining search focus", async () => {
    const { select, dialog, search } = renderSwitcher();
    const user = userEvent.setup();
    await user.keyboard("{ArrowDown}");
    const task = dialog.getByRole("option", { name: /Release Local Running/, selected: true });
    expect(document.activeElement).toBe(search);
    expect(search.getAttribute("aria-activedescendant")).toBe(task.id);

    await user.keyboard("{ArrowDown}{ArrowUp}{Enter}");
    expect(select).toHaveBeenCalledExactlyOnceWith(tabs[2].tab_key);
  });

  it("dispatches a clicked result and keeps the close button independently keyboard accessible", async () => {
    const { select, dismiss, dialog } = renderSwitcher();
    const user = userEvent.setup();
    const close = dialog.getByRole("button", { name: "Close" });
    await user.tab();
    expect(document.activeElement).toBe(close);
    await user.keyboard("{Enter}");
    expect(dismiss).toHaveBeenCalledOnce();
    expect(select).not.toHaveBeenCalled();

    await user.click(dialog.getByRole("option", { name: /Release Local Running/ }));
    expect(select).toHaveBeenCalledExactlyOnceWith(tabs[2].tab_key);
  });
});
