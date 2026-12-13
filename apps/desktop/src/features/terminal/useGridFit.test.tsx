// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TerminalAppearanceProvider } from "./TerminalAppearanceContext";
import { useGridFit } from "./useGridFit";
import type { XtermRenderer } from "./XtermRenderer";

const preference = "ctmux.desktop.terminal_text_size";
const grid = { columns: 80, rows: 24, pixel_width: null, pixel_height: null };

afterEach(() => {
  cleanup();
  localStorage.removeItem(preference);
});

function mount() {
  const stop = vi.fn();
  const observeGridFit = vi.fn<XtermRenderer["observeGridFit"]>(() => stop);
  const renderer = { observeGridFit };
  const initialProps: { session: string | null; columns: number } = { session: "first", columns: 80 };
  const view = renderHook(({ session, columns }) => useGridFit(renderer, session, { ...grid, columns }), {
    wrapper: TerminalAppearanceProvider, initialProps,
  });
  const fit = () => view.result.current!;
  act(() => fit().toggle());
  expect(observeGridFit).toHaveBeenCalledExactlyOnceWith({ columns: 80, rows: 24 }, 13, expect.any(Function));
  const change = observeGridFit.mock.calls[0][2];
  act(() => change({ size: 10, clipped: false }));
  expect(fit()).toMatchObject({ enabled: true, size: 10 });
  expect(localStorage.getItem(preference)).toBeNull();
  return { ...view, fit, change, stop, observeGridFit };
}

describe("local text fitting", () => {
  it.each([null, "second"])("drops fit when leaving the fixed grid for %s", (session) => {
    const { rerender, fit, change, stop } = mount();
    rerender({ session, columns: 80 });
    expect(stop).toHaveBeenCalledOnce();
    if (!session) expect(fit()).toBeUndefined();
    else expect(fit().enabled).toBe(false);
    act(() => change({ size: 8, clipped: true }));
    rerender({ session: "first", columns: 80 });
    expect(fit()).toMatchObject({ enabled: false, size: 13, clipped: false });
    expect(localStorage.getItem(preference)).toBeNull();
  });

  it("refits on shared grid changes and applies manual adjustments from the displayed size", () => {
    const { rerender, fit, observeGridFit, stop } = mount();
    rerender({ session: "first", columns: 80 });
    expect(observeGridFit).toHaveBeenCalledOnce();
    rerender({ session: "first", columns: 100 });
    expect(stop).toHaveBeenCalledOnce();
    expect(observeGridFit).toHaveBeenLastCalledWith({ columns: 100, rows: 24 }, 13, expect.any(Function));
    act(() => observeGridFit.mock.calls[1][2]({ size: 8, clipped: true }));
    expect(fit()).toMatchObject({ enabled: true, size: 8, clipped: true });
    act(() => fit().adjust("increase"));
    expect(fit()).toMatchObject({ enabled: false, size: 9, clipped: false });
    expect(localStorage.getItem(preference)).toBe("9");
    expect(stop).toHaveBeenCalledTimes(2);
  });
});
