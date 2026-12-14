// @vitest-environment jsdom
import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { RecentTabOption } from "../../features/tabs/recentTabs";
import { RecentTabSwitcher } from "./RecentTabSwitcher";

afterEach(cleanup);

const tabs: readonly RecentTabOption[] = [
  { tab_key: "local:build", kind: "session", title: "Build", host: "Local", directory: "~/src/build", status: "Live" },
  { tab_key: "ssh:staging:build", kind: "session", title: "Build", host: "Staging", directory: "/srv/deploy", status: "Saved", host_color: "#91b7f2" },
  { tab_key: "task:local:release", kind: "task", title: "Release", host: "Local", status: "Running" },
];

function renderSwitcher(unseen_output_keys?: ReadonlySet<string>) {
  const select = vi.fn();
  const dismiss = vi.fn();
  const switcher = (keys?: ReadonlySet<string>) => (
    <RecentTabSwitcher tabs={tabs} active_key={tabs[0].tab_key} unseen_output_keys={keys} on_select={select} on_dismiss={dismiss} />
  );
  const { rerender } = render(switcher(unseen_output_keys));
  const dialog = within(screen.getByRole("dialog", { name: "Switch tab" }));
  return {
    select, dismiss, dialog, search: dialog.getByRole("combobox", { name: "Find a tab" }),
    mark: (...keys: string[]) => rerender(switcher(new Set(keys))),
  };
}

describe("RecentTabSwitcher", () => {
  it("marks pinned shells and tasks without changing recent order or the default selection", async () => {
    const select = vi.fn();
    const user = userEvent.setup();
    render(<RecentTabSwitcher
      tabs={tabs}
      active_key={tabs[0].tab_key}
      pinned_tab_keys={new Set([tabs[2].tab_key, tabs[0].tab_key])}
      unseen_output_keys={new Set([tabs[2].tab_key])}
      on_select={select}
      on_dismiss={vi.fn()}
    />);
    const options = screen.getAllByRole("option");
    expect(options.map((item) => item.getAttribute("data-tab-key"))).toEqual(tabs.map((tab) => tab.tab_key));
    expect(options.map((item) => !!item.querySelector(".recent-tab-pin"))).toEqual([true, false, true]);
    expect(options[0].getAttribute("aria-current")).toBe("true");
    expect(options.map((item) => item.getAttribute("aria-description"))).toEqual(["Pinned tab", null, "Pinned tab"]);
    expect(screen.getByRole("option", { name: /Release Local Running Unseen output/ })).toBe(options[2]);
    expect(screen.getByRole("option", { selected: true })).toBe(options[1]);
    await user.keyboard("{Enter}");
    expect(select).toHaveBeenCalledExactlyOnceWith(tabs[1].tab_key);
  });

  it("keeps the distinct part of long tab names visible with exact filter matches", async () => {
    const prefix = "Background integration tests · ";
    const options = [tabs[0], tabs[2]].map((tab, i) => ({ ...tab, title: prefix + (i ? "west" : "east") }));
    const user = userEvent.setup();
    render(<RecentTabSwitcher tabs={options} active_key={null} on_select={vi.fn()} on_dismiss={vi.fn()} />);
    const title = screen.getByTitle(options[1].title);
    expect(title.querySelector(".distinct-label > bdi")?.textContent).toBe(" west");
    await user.type(screen.getByRole("combobox"), "WEST");
    const filtered = screen.getByTitle(options[1].title);
    expect(filtered.textContent).toBe(options[1].title);
    expect(filtered.querySelector(".distinct-label > bdi mark")?.textContent).toBe("west");
    expect(screen.getByRole("option").getAttribute("aria-label")).toContain(options[1].title);
  });

  it("keeps the distinguishing host text stable while filtering a group of similar hosts", async () => {
    const options = ["Build west region", "Build east region"].map((host) => ({
      ...tabs[1], tab_key: host, host,
    }));
    const user = userEvent.setup();
    render(<RecentTabSwitcher tabs={options} active_key={null} on_select={vi.fn()} on_dismiss={vi.fn()} />);
    const host = screen.getByTitle("Build west region");
    expect(host.textContent).toBe("Build west region");
    expect(host.querySelector(".distinct-label > bdi")?.textContent).toBe(" west region");
    await user.type(screen.getByRole("combobox"), "WEst");
    const selected = screen.getByRole("option", { name: "Build Build west region Saved /srv/deploy" });
    expect(selected.querySelector(".distinct-label > bdi")?.textContent).toBe(" west region");
    expect(selected.querySelector(".recent-tab-host mark")?.textContent).toBe("west");
    const search = screen.getByRole("combobox");
    await user.clear(search);
    await user.type(search, "build");
    expect(host.textContent).toBe("Build west region");
    expect(host.querySelector("mark")?.textContent).toBe("Build");
    expect(host.querySelector(".distinct-label > bdi")?.textContent).toBe(" west region");
    await user.type(search, " west");
    expect(host.textContent).toBe("Build west region");
    expect(host.querySelector("mark")?.textContent).toBe("Build west");
  });

  it("highlights matching fields without changing the tab path or accessible name", async () => {
    const directory = "/srv/Projects/client/src";
    const switcher = <RecentTabSwitcher tabs={[{ ...tabs[1], directory }]} active_key={null}
      on_select={vi.fn()} on_dismiss={vi.fn()} />;
    function highlighted(root = document.body) {
      const option = within(root).getByRole("option", { name: `Build Staging Saved ${directory}` });
      const folder = option.querySelector<HTMLElement>(".directory-label")!;
      expect(folder.title).toBe(directory);
      expect(folder.textContent).toBe(directory);
      return folder.querySelector("mark")?.textContent;
    }
    const initial = document.createElement("div");
    initial.innerHTML = renderToStaticMarkup(switcher);
    expect(highlighted(initial)).toBeUndefined();

    const user = userEvent.setup();
    render(switcher);
    const search = screen.getByRole("combobox", { name: "Find a tab" });
    await user.type(search, "bUI STAg saVED PROjects");
    const option = screen.getByRole("option", { name: `Build Staging Saved ${directory}` });
    expect(option.querySelector(".recent-tab-title mark")?.textContent).toBe("Bui");
    expect(option.querySelector(".recent-tab-host mark")?.textContent).toBe("Stag");
    expect(option.querySelector(".recent-tab-status mark")?.textContent).toBe("Saved");
    expect(highlighted()).toBe("Projects");
    await user.clear(search);
    expect(screen.getByRole("option").querySelector("mark")).toBeNull();
    expect(highlighted()).toBeUndefined();
    await user.type(search, "Staging");
    expect(highlighted()).toBeUndefined();
  });

  it("explains hidden matches once per field without revealing other command or connection details", async () => {
    const tab: RecentTabOption = { ...tabs[1], search_context: {
      command: "cargo build --watch --internal-flag", path: "depot/scratch", host: "edge-gateway",
    } };
    const user = userEvent.setup();
    render(<RecentTabSwitcher tabs={[tab]} active_key={null} on_select={vi.fn()} on_dismiss={vi.fn()} />);
    const search = screen.getByRole("combobox");
    await user.type(search, "BuILD");
    expect(screen.getByRole("option").querySelector(".recent-tab-match")).toBeNull();
    await user.type(search, " CaRgO cargo WaTch DePot EDGE");
    const option = screen.getByRole("option", { name: "Build Staging Saved /srv/deploy", selected: true });
    const compact = (text: string | null) => text?.replace(/[\s:,·]+/g, "");
    const matches = Array.from(option.querySelectorAll(".recent-tab-match"), (node) => compact(node.textContent));
    expect(matches.slice().sort()).toEqual(["Command CaRgO WaTch", "Full path DePot", "SSH host EDGE"].map(compact));
    expect(compact(option.getAttribute("aria-description"))).toBe(matches.join(""));
    expect(option.outerHTML).not.toMatch(/internal-flag|scratch|gateway/);
    await user.clear(search);
    expect(screen.getByRole("option").querySelector(".recent-tab-match")).toBeNull();
    expect(screen.getByRole("option").hasAttribute("aria-description")).toBe(false);
  });

  it("keeps task program matches keyboard-selectable without changing the accessible name", async () => {
    const select = vi.fn();
    const task = { ...tabs[2], search_context: { program: "cargo-runner" } };
    const user = userEvent.setup();
    render(<RecentTabSwitcher tabs={[tabs[0], task]} active_key={null} on_select={select} on_dismiss={vi.fn()} />);
    const search = screen.getByRole("combobox");
    await user.type(search, "CaRgO");
    const option = screen.getByRole("option", { name: "Release Local Running", selected: true });
    expect(option.querySelector(".recent-tab-match")?.textContent).toMatch(/Program.*CaRgO/);
    expect(option.getAttribute("aria-description")).toMatch(/Program.*CaRgO/);
    expect(option.outerHTML).not.toContain("runner");
    expect(search.getAttribute("aria-activedescendant")).toBe(option.id);
    await user.keyboard("{Enter}");
    expect(select).toHaveBeenCalledExactlyOnceWith(task.tab_key);
  });

  it("combines unseen output with typed filters and keeps keyboard focus in search", async () => {
    const { select, dialog, search } = renderSwitcher(new Set([tabs[2].tab_key]));
    const user = userEvent.setup();
    await user.type(search, "build");
    const filter = dialog.getByRole("button", { name: "Unseen output 1", pressed: false });
    await user.click(filter);
    expect(document.activeElement).toBe(search);
    expect(filter.getAttribute("aria-pressed")).toBe("true");
    expect(dialog.getByRole("status").textContent).toBe("No matching tabs");
    await user.keyboard("{Enter}");
    expect(select).not.toHaveBeenCalled();
    await user.clear(search);
    expect(dialog.getByRole("option", { name: /Release Local Running Unseen output/, selected: true })).toBeTruthy();
    await user.keyboard("{Enter}");
    expect(select).toHaveBeenCalledExactlyOnceWith(tabs[2].tab_key);
  });

  it("reflects incoming output without moving a keyboard selection and lets an empty filter be cleared", async () => {
    const { select, dialog, search, mark } = renderSwitcher();
    const user = userEvent.setup();
    expect(dialog.queryByRole("button", { name: /Unseen output/ })).toBeNull();
    await user.keyboard("{ArrowDown}");
    mark(tabs[1].tab_key, tabs[2].tab_key);
    expect(dialog.getByRole("option", { selected: true }).textContent).toContain("Release");
    await user.tab();
    expect(document.activeElement).toBe(dialog.getByRole("button", { name: "Unseen output 2" }));
    await user.keyboard("{Enter}");
    expect(document.activeElement).toBe(search);
    expect(dialog.getAllByRole("option")).toHaveLength(2);
    mark();
    expect(dialog.queryByRole("option")).toBeNull();
    await user.click(dialog.getByRole("button", { name: "Unseen output 0", pressed: true }));
    expect(dialog.getAllByRole("option")).toHaveLength(3);
    expect(document.activeElement).toBe(search);
    expect(select).not.toHaveBeenCalled();
  });

  it("keeps Enter on the filtered result when another tab gains output above it", async () => {
    const { select, dialog, mark } = renderSwitcher(new Set([tabs[2].tab_key]));
    const user = userEvent.setup();
    await user.click(dialog.getByRole("button", { name: "Unseen output 1" }));
    expect(dialog.getByRole("option", { selected: true }).textContent).toContain("Release");
    mark(tabs[1].tab_key, tabs[2].tab_key);
    expect(dialog.getAllByRole("option")).toHaveLength(2);
    await user.keyboard("{Enter}");
    expect(select).toHaveBeenCalledExactlyOnceWith(tabs[2].tab_key);
  });

  it("focuses search and accepts the previous tab respecting its host identity", async () => {
    const { select, dismiss, dialog, search } = renderSwitcher();
    expect(document.activeElement).toBe(search);
    const previous = dialog.getByRole("option", { name: /Build Staging Saved \/srv\/deploy/, selected: true });
    expect(search.getAttribute("aria-activedescendant")).toBe(previous.id);
    expect(previous.getAttribute("data-tab-key")).toBe(tabs[1].tab_key);
    const current = dialog.getByRole("option", { name: "Build Local Live ~/src/build", current: true });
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
