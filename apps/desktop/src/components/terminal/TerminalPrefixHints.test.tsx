// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { resolvePrefix } from "../../features/commands/prefixKeymap";
import type { TerminalPrefixSettings } from "../../lib/types";
import { TerminalPrefixHints } from "./TerminalPrefixHints";

afterEach(cleanup);

function keymap(bindings: TerminalPrefixSettings["bindings"] = []) {
  return resolvePrefix({ schema_version: 1, overrides: [], prefix: { key: "Ctrl+A", bindings } }, new Map(), "other");
}

function keys() {
  return [...screen.getByRole("status").querySelectorAll("kbd")].map((key) => key.textContent);
}

it("shows essential shortcuts first and groups complete arrow sets in help", () => {
  const map = keymap();
  const view = render(<TerminalPrefixHints mode="prefix" multiple={false} keymap={map} />);
  expect(keys()).toEqual(["V", "S", "C", "?", "Esc"]);
  view.rerender(<TerminalPrefixHints mode="prefix" multiple keymap={map} />);
  expect(keys()).toEqual(["V", "S", "Arrows", "?", "Esc"]);
  view.rerender(<TerminalPrefixHints mode="help" multiple keymap={map} />);
  expect(keys()).toEqual(["V", "S", "Arrows", "Ctrl+Arrows", "Alt+Arrows", "Z", "Q", "L", "M", "!", "X", "N", "P", "B", "C", ":", "?"]);
  expect(screen.getByText("Terminate pane…").querySelector("kbd")?.textContent).toBe("X");
  expect(screen.getByText(/Ctrl\+A again/)).toBeTruthy();
  view.rerender(<TerminalPrefixHints mode="move" multiple keymap={map} />);
  expect(keys()).toEqual(["Arrows"]);
  expect(screen.getByText("Enter or Esc finishes")).toBeTruthy();
});

it("respects remapped, reversed and unbound shortcuts without advertising the default arrows", () => {
  const map = keymap([
    { command_id: "pane.split_right", key: "%" },
    { command_id: "pane.split_below", key: null },
    { command_id: "pane.terminate", key: null },
    { command_id: "pane.focus_left", key: "H" },
    { command_id: "pane.resize_right", key: null },
    { command_id: "pane.move_up", key: "Down" },
    { command_id: "pane.move_down", key: "Up" },
  ]);
  const view = render(<TerminalPrefixHints mode="prefix" multiple keymap={map} />);
  expect(keys()).toEqual(["%", "Q", "?", "Esc"]);
  view.rerender(<TerminalPrefixHints mode="help" multiple keymap={map} />);
  expect(keys().slice(0, 9)).toEqual(["%", "H", "→", "↑", "↓", "Ctrl+←", "Ctrl+↑", "Ctrl+↓", "Alt+Arrows"]);
  expect(screen.queryByText("Split below")).toBeNull();
  expect(screen.queryByText("Terminate pane…")).toBeNull();
  view.rerender(<TerminalPrefixHints mode="move" multiple keymap={map} />);
  expect(keys()).toEqual(["←", "→", "↓", "↑"]);
  expect(screen.getByText("↓").getAttribute("aria-label")).toBe("Down");
});
