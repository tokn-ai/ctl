// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { SessionActionDialog } from "./SessionActionDialog";

afterEach(cleanup);

it.each(["terminate", "remove"] as const)("disables %s if the target disappeared", (action) => {
  const confirm = vi.fn();
  const cancel = vi.fn();
  render(<SessionActionDialog action={action} tab_open={false} shortcut="" on_confirm={confirm} on_cancel={cancel} />);
  const dialog = screen.getByRole("dialog", { description: /no longer available/ });
  const button = screen.getByRole("button", { name: action === "terminate" ? "Terminate session" : "Remove from workspace" });
  expect(button).toHaveProperty("disabled", true);
  fireEvent.click(button);
  fireEvent.keyDown(dialog, { key: "Enter" });
  expect(confirm).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(cancel).toHaveBeenCalledOnce();
});
