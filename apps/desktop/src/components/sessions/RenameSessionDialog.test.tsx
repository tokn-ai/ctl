// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import type { SessionSummary } from "../../lib/types";
import { RenameSessionDialog } from "./RenameSessionDialog";

afterEach(cleanup);

const session: SessionSummary = {
  target: { kind: "local" }, session_id: "first", name: "build", status: "running",
  terminal_size: { columns: 80, rows: 24, pixel_width: null, pixel_height: null }, next_sequence: "0",
};

function setup() {
  const user = userEvent.setup();
  const rename = vi.fn<(name: string) => Promise<void>>().mockResolvedValue(undefined);
  const close = vi.fn();
  render(<RenameSessionDialog session={session} on_rename={rename} on_close={close} />);
  return {
    user, rename, close,
    input: screen.getByRole<HTMLInputElement>("textbox", { name: "Session name" }),
    submit: screen.getByRole<HTMLButtonElement>("button", { name: "Rename" }),
  };
}

it("explains the shared change and name limits before editing, and lets Escape dismiss the dialog", async () => {
  const { input, submit, user, rename, close } = setup();
  const dialog = screen.getByRole("dialog");
  expect(dialog.textContent).toMatch(/everyone/i);
  expect(screen.getByRole("textbox", { description: /underscore.*64/i })).toBe(input);
  expect(document.activeElement).toBe(input);
  expect(input).toMatchObject({ value: session.name, selectionStart: 0, selectionEnd: session.name.length });
  expect(submit.disabled).toBe(true);
  await user.keyboard("{Enter}");
  expect(close).not.toHaveBeenCalled();
  await user.keyboard("{Escape}");
  expect(close).toHaveBeenCalledOnce();
  expect(rename).not.toHaveBeenCalled();
});

it.each(["  ", "build logs", "build/logs", "日志", "a".repeat(65)])(
  "blocks invalid draft %j before submission and allows correction without moving focus",
  async (value) => {
    const { input, submit, user, rename, close } = setup();
    fireEvent.change(input, { target: { value } });
    expect(input.getAttribute("aria-invalid")).toBe("true");
    expect(submit.disabled).toBe(true);
    await user.keyboard("{Enter}");
    expect(rename).not.toHaveBeenCalled();
    expect(close).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(input);
    fireEvent.change(input, { target: { value: "build-logs" } });
    expect(input.getAttribute("aria-invalid")).not.toBe("true");
    expect(submit.disabled).toBe(false);
    await user.keyboard("{Enter}");
    expect(rename).toHaveBeenCalledExactlyOnceWith("build-logs");
    expect(close).toHaveBeenCalledOnce();
  },
);

it.each(["x", " A1._-z ", "a".repeat(64)])("accepts the portable name %j after trimming", async (value) => {
  const { input, submit, user, rename, close } = setup();
  fireEvent.change(input, { target: { value } });
  await user.click(submit);
  expect(rename).toHaveBeenCalledExactlyOnceWith(value.trim());
  expect(close).toHaveBeenCalledOnce();
});

it("keeps a rejected name editable and clears the duplicate warning when the user corrects it", async () => {
  const { user, rename, close } = setup();
  rename.mockRejectedValueOnce({ code: "session_already_exists" });
  await user.keyboard("test{Enter}");
  expect((await screen.findByRole("alert")).textContent).toMatch(/already/i);
  expect(close).not.toHaveBeenCalled();
  const retry = screen.getByRole<HTMLInputElement>("textbox", { name: "Session name" });
  expect(document.activeElement).toBe(retry);
  expect(retry.value).toBe("test");
  await user.clear(retry);
  await user.keyboard("test-2");
  expect(screen.queryByRole("alert")).toBeNull();
  await user.keyboard("{Enter}");
  expect(rename.mock.calls).toEqual([["test"], ["test-2"]]);
  expect(close).toHaveBeenCalledOnce();
});
