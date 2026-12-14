// @vitest-environment jsdom
import { StrictMode } from "react";
import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { TerminalGridIndicator } from "./TerminalGridIndicator";

beforeEach(() => { vi.useFakeTimers(); });
afterEach(() => { cleanup(); vi.useRealTimers(); });

function grid(columns: number, rows: number) {
  return <StrictMode><TerminalGridIndicator columns={columns} rows={rows} /></StrictMode>;
}

it("starts quietly and shows changes until 750 ms after the last new grid", () => {
  const { container, rerender } = render(grid(80, 24));
  expect(container.textContent).toBe("");
  rerender(grid(96, 24));
  expect(container.textContent).toBe("96 × 24");
  act(() => vi.advanceTimersByTime(600));
  rerender(grid(96, 30));
  act(() => vi.advanceTimersByTime(300));
  expect(container.textContent).toBe("96 × 30");
  rerender(grid(96, 30));
  act(() => vi.advanceTimersByTime(450));
  expect(container.textContent).toBe("");
  rerender(grid(80, 24));
  expect(container.textContent).toBe("80 × 24");
});

it("drops the pending timer when leaving a resized terminal", () => {
  const { rerender, unmount } = render(grid(80, 24));
  const count = vi.getTimerCount();
  rerender(grid(80, 26));
  expect(vi.getTimerCount()).toBe(count + 1);
  unmount();
  expect(vi.getTimerCount()).toBe(count);
});
