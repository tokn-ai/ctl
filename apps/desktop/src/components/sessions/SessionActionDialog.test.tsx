// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { SessionActionDialog } from "./SessionActionDialog";
import type { SessionSummary, ViewLayout } from "../../lib/types";

afterEach(cleanup);

const leaf: ViewLayout = { kind: "terminal", terminal_id: "pane" };
const split: ViewLayout = { kind: "split", axis: "horizontal", children: [leaf, { ...leaf, terminal_id: "side" }] };
const session: SessionSummary = {
  name: "Build", session_id: "build", target: { kind: "local" }, status: "running", next_sequence: "1",
  terminal_size: { columns: 80, rows: 24, pixel_width: null, pixel_height: null },
};

it("omits single panes and stale layouts when the session ends", () => {
  const props = { action: "remove", session, tab_open: true, shortcut: "", on_confirm: vi.fn(), on_cancel: vi.fn() } as const;
  const { rerender } = render(<SessionActionDialog {...props} layout={leaf} />);
  const dialog = screen.getByRole("dialog");
  expect(dialog.querySelector(".session-action-folder")).toBeNull();
  expect(dialog.textContent).not.toContain("Last seen with");
  rerender(<SessionActionDialog {...props} layout={split} />);
  expect(dialog.textContent).toContain("Last seen with 2 panes");
  rerender(<SessionActionDialog {...props} layout={split} session={{ ...session, status: "exited" }} />);
  expect(dialog.textContent).not.toContain("Last seen with");
  expect(dialog.textContent).toContain("saved entry");
});

it("labels retained and focused folders separately and leaves Cancel focused", () => {
  const props = { action: "terminate", session, tab_open: true, layout: split, shortcut: "", on_confirm: vi.fn(), on_cancel: vi.fn() } as const;
  const { rerender } = render(<SessionActionDialog {...props} folder={{ display: "~/build/api", focused: true }} />);
  const dialog = screen.getByRole("dialog");
  expect(dialog.textContent).toContain("Focused pane folder");
  expect(screen.getByTitle("~/build/api").textContent).toBe("~/build/api");
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Cancel" }));
  rerender(<SessionActionDialog {...props} folder={{ display: "~/saved", focused: false }} />);
  expect(dialog.textContent).toContain("Last known folder");
  expect(dialog.textContent).toContain("~/saved");
  expect(dialog.textContent).not.toContain("Focused pane folder");
  expect(dialog.textContent).not.toContain("~/build/api");
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Cancel" }));
  expect(props.on_confirm).not.toHaveBeenCalled();
});

it("blocks termination if the host is paused with the dialog open", () => {
  const remote: SessionSummary = {
    ...session, target: { kind: "ssh", host_id: "remote", destination: "remote.invalid" },
  };
  const props = {
    action: "terminate", session: remote, tab_open: true, shortcut: "Ctrl+Q",
    on_confirm: vi.fn(), on_cancel: vi.fn(),
  } as const;
  const { rerender } = render(<SessionActionDialog {...props} />);
  const confirm = screen.getByRole("button", { name: "Terminate session" });
  expect(confirm).toHaveProperty("disabled", false);
  rerender(<SessionActionDialog {...props} host_paused />);
  const dialog = screen.getByRole("dialog", { description: /Connect host first/ });
  expect(dialog.textContent).not.toContain("Ctrl+Q");
  expect(confirm).toHaveProperty("disabled", true);
  fireEvent.click(confirm);
  fireEvent.keyDown(dialog, { key: "Enter" });
  expect(props.on_confirm).not.toHaveBeenCalled();
  rerender(<SessionActionDialog {...props} host_paused={false} />);
  expect(confirm).toHaveProperty("disabled", false);
});

it.each(["terminate", "remove"] as const)("disables %s if the target disappeared", (action) => {
  const confirm = vi.fn();
  const cancel = vi.fn();
  render(<SessionActionDialog action={action} layout={split} tab_open={false} shortcut="" on_confirm={confirm} on_cancel={cancel} />);
  const dialog = screen.getByRole("dialog", { description: /no longer available/ });
  expect(dialog.textContent).not.toContain("Last seen with");
  const button = screen.getByRole("button", { name: action === "terminate" ? "Terminate session" : "Remove from workspace" });
  expect(button).toHaveProperty("disabled", true);
  fireEvent.click(button);
  fireEvent.keyDown(dialog, { key: "Enter" });
  expect(confirm).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(cancel).toHaveBeenCalledOnce();
});
