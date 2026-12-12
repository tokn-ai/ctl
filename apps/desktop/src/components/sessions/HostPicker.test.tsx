// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { targetKey } from "../../features/targets/targets";
import { hostFromTarget } from "../../features/workspace/workspaceModel";
import type { ConnectionTarget, WorkspaceHost } from "../../lib/types";
import { HostPicker } from "./HostPicker";

afterEach(cleanup);

const local: ConnectionTarget = { kind: "local" };
const west: ConnectionTarget = {
  kind: "ssh", host_id: "west", host_name: "Build West", destination: "private-route",
  ssh_config_alias: "vector-network", hostname: "cobalt-internal.invalid",
};
const east: ConnectionTarget = { kind: "ssh", host_id: "east", host_name: "Build East", destination: "other" };
const hosts: WorkspaceHost[] = [hostFromTarget(west), { ...hostFromTarget(east), source: "ssh_config" }];

function openPicker() {
  const onSelect = vi.fn();
  const onCancel = vi.fn();
  const picker = (targets: readonly ConnectionTarget[]) => <HostPicker title="Pick host" description="Choose a destination"
    targets={targets} hosts={hosts} onSelect={onSelect} onCancel={onCancel} />;
  const { rerender } = render(picker([east, local, west]));
  const search = screen.getByRole("combobox", { name: "Filter hosts" });
  return { user: userEvent.setup(), search, onSelect, onCancel, removeWest: () => rerender(picker([east, local])) };
}

it("filters across group and host labels and keeps keyboard focus in the search field", async () => {
  const { user, search, onSelect } = openPicker();
  expect(document.activeElement).toBe(search);
  for (const group of ["This machine", "Saved hosts", "SSH config · Virtual"]) expect(screen.getByText(group)).toBeTruthy();
  await user.type(search, "  vIrTual   EAsT ");
  const east_option = screen.getByRole("option", { name: "Build East", selected: true });
  expect(screen.getAllByRole("option")).toHaveLength(1);
  expect(east_option.querySelector("mark")?.textContent).toBe("East");
  await user.clear(search);
  expect(screen.getAllByRole("option")).toHaveLength(3);
  expect(screen.getByRole("listbox").querySelector("mark")).toBeNull();
  await user.keyboard("{ArrowDown}");
  const selected = screen.getByRole("option", { name: "Build West", selected: true });
  expect(search.getAttribute("aria-activedescendant")).toBe(selected.id);
  expect(document.activeElement).toBe(search);
  await user.keyboard("{Enter}");
  expect(onSelect).toHaveBeenCalledExactlyOnceWith({ target_key: targetKey(west), query: "" });
});

it("clears a filter with the keyboard and keeps focus in the picker", async () => {
  const { user, search, onSelect, onCancel } = openPicker();
  await user.type(search, "East");
  await user.tab();
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Clear filter" }));
  await user.keyboard("{Enter}");
  expect(document.activeElement).toBe(search);
  expect(search).toHaveProperty("value", "");
  expect(screen.getByRole("option", { name: "local", selected: true })).toBeTruthy();
  expect(onSelect).not.toHaveBeenCalled();
  expect(onCancel).not.toHaveBeenCalled();
});

it("shows only the typed SSH alias and hostname terms and cancels on Escape", async () => {
  const { user, search, onSelect, onCancel } = openPicker();
  await user.type(search, "VecTor CoBALT");
  const option = screen.getByRole("option", { name: "Build West" });
  expect(option.textContent).toContain("VecTor");
  expect(option.textContent).toContain("CoBALT");
  expect(option.outerHTML).not.toMatch(/network|internal|private-route|invalid/);
  await user.keyboard("{Escape}");
  expect(onCancel).toHaveBeenCalledOnce();
  expect(onSelect).not.toHaveBeenCalled();
});

it.each(["arrow", "click", "edit"])("requires a new choice by %s if the highlighted host disappears", async (action) => {
  const { user, search, removeWest, onSelect } = openPicker();
  await user.type(search, "Build");
  expect(screen.getByRole("option", { name: "Build West", selected: true })).toBeTruthy();
  removeWest();
  expect(search.hasAttribute("aria-activedescendant")).toBe(false);
  await user.keyboard("{Enter}");
  expect(onSelect).not.toHaveBeenCalled();
  if (action === "click") await user.click(screen.getByRole("option", { name: "Build East" }));
  else {
    await user.keyboard(action === "arrow" ? "{ArrowDown}" : " East");
    expect(screen.getByRole("option", { name: "Build East", selected: true })).toBeTruthy();
    await user.keyboard("{Enter}");
  }
  expect(onSelect).toHaveBeenCalledExactlyOnceWith({ target_key: targetKey(east), query: action === "edit" ? "Build East" : "Build" });
});
