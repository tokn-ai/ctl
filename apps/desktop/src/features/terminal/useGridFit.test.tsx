// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TerminalAppearanceProvider } from "./TerminalAppearanceContext";
import { useGridFit } from "./useGridFit";
import type { XtermRenderer } from "./XtermRenderer";

const preference = "ctmux.desktop.terminal_text_size";
const grid = { columns: 80, rows: 24, pixel_width: null, pixel_height: null };
const sessions = new Set(["first", "second"]);

interface GridProps {
  session: string | null;
  columns?: number;
  open?: ReadonlySet<string>;
  resize?: boolean;
}

afterEach(() => {
  cleanup();
  localStorage.removeItem(preference);
});

function mount() {
  const stop = vi.fn();
  const observeGridFit = vi.fn<XtermRenderer["observeGridFit"]>(() => stop);
  const renderer = { observeGridFit };
  const initialProps: GridProps = { session: "first" };
  const view = renderHook(({ session, columns = 80, open = sessions, resize = false }: GridProps) =>
    useGridFit(renderer, session, { ...grid, columns }, open, resize),
  { wrapper: TerminalAppearanceProvider, initialProps });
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
  it.each([null, "second"])("remeasures on return after showing %s without fitting the other tab", (session) => {
    const { rerender, fit, change, stop, observeGridFit } = mount();
    rerender({ session });
    expect(stop).toHaveBeenCalledOnce();
    expect(observeGridFit).toHaveBeenCalledOnce();
    if (!session) expect(fit()).toBeUndefined();
    else expect(fit()).toMatchObject({ enabled: false, size: 13 });
    rerender({ session: "first" });
    expect(fit()).toMatchObject({ enabled: true, size: 13, clipped: false });
    expect(observeGridFit).toHaveBeenCalledTimes(2);
    act(() => observeGridFit.mock.calls[1][2]({ size: 11, clipped: false }));
    act(() => change({ size: 8, clipped: true }));
    expect(fit()).toMatchObject({ enabled: true, size: 11, clipped: false });
    expect(localStorage.getItem(preference)).toBeNull();
  });

  it("forgets closed grids even while another fitted tab stays visible", () => {
    const { rerender, fit, observeGridFit, stop } = mount();
    rerender({ session: "second" });
    act(() => fit().toggle());
    act(() => observeGridFit.mock.calls[1][2]({ size: 8, clipped: true }));
    rerender({ session: "second", open: new Set(["second"]) });
    expect(fit()).toMatchObject({ enabled: true, size: 8, clipped: true });
    expect(stop).toHaveBeenCalledOnce();
    expect(observeGridFit).toHaveBeenCalledTimes(2);
    rerender({ session: "first" });
    expect(fit()).toMatchObject({ enabled: false, size: 13, clipped: false });
    expect(observeGridFit).toHaveBeenCalledTimes(2);
  });

  it("turns off fit only for the grid switched to automatic resize", () => {
    const { rerender, fit, stop, observeGridFit } = mount();
    rerender({ session: null, resize: true });
    rerender({ session: "second" });
    act(() => fit().toggle());
    rerender({ session: "second", resize: true });
    expect(stop).toHaveBeenCalledTimes(2);
    expect(fit()).toBeUndefined();
    rerender({ session: "second" });
    expect(fit().enabled).toBe(false);
    rerender({ session: "first" });
    expect(fit().enabled).toBe(true);
    expect(observeGridFit).toHaveBeenCalledTimes(3);
    expect(localStorage.getItem(preference)).toBeNull();
  });

  it("stops listening on toggle and unmount and ignores measurements from an earlier opt-in", () => {
    const { fit, change, stop, unmount } = mount();
    act(() => fit().toggle());
    expect(stop).toHaveBeenCalledOnce();
    expect(fit()).toMatchObject({ enabled: false, size: 13 });
    act(() => fit().toggle());
    act(() => change({ size: 8, clipped: true }));
    expect(fit()).toMatchObject({ enabled: true, size: 13, clipped: false });
    unmount();
    expect(stop).toHaveBeenCalledTimes(2);
  });

  it("refits on shared grid changes and applies manual adjustments from the displayed size", () => {
    const { rerender, fit, observeGridFit, stop, change } = mount();
    rerender({ session: "first", columns: 80 });
    expect(observeGridFit).toHaveBeenCalledOnce();
    rerender({ session: "first", columns: 100 });
    expect(stop).toHaveBeenCalledOnce();
    expect(fit()).toMatchObject({ enabled: true, size: 10 });
    expect(observeGridFit).toHaveBeenLastCalledWith({ columns: 100, rows: 24 }, 13, expect.any(Function));
    act(() => observeGridFit.mock.calls[1][2]({ size: 8, clipped: true }));
    act(() => change({ size: 12, clipped: false }));
    expect(fit()).toMatchObject({ enabled: true, size: 8, clipped: true });
    act(() => fit().adjust("increase"));
    expect(fit()).toMatchObject({ enabled: false, size: 9, clipped: false });
    expect(localStorage.getItem(preference)).toBe("9");
    expect(stop).toHaveBeenCalledTimes(2);
  });

  it("refits other opted-in tabs against a changed text preference", () => {
    const { rerender, fit, observeGridFit } = mount();
    rerender({ session: "second" });
    act(() => fit().toggle());
    act(() => fit().adjust("increase"));
    expect(fit()).toMatchObject({ enabled: false, size: 14 });
    rerender({ session: "first" });
    expect(fit()).toMatchObject({ enabled: true, size: 14 });
    expect(observeGridFit).toHaveBeenLastCalledWith({ columns: 80, rows: 24 }, 14, expect.any(Function));
    rerender({ session: "second" });
    expect(fit()).toMatchObject({ enabled: false, size: 14 });
  });
});
