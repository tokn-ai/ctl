// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { observePaneResize, revealPaneOutput } from "./paneViewport";

afterEach(() => { vi.unstubAllGlobals(); });

function watchPane(width = 320, height = 240) {
  const viewport = document.createElement("div");
  const pane = document.createElement("div");
  viewport.append(pane);
  let size = { width: 600, height: 400 };
  Object.defineProperties(viewport, {
    clientWidth: { get: () => size.width },
    clientHeight: { get: () => size.height },
    scrollWidth: { value: 1400 },
    scrollHeight: { value: 900 },
  });
  viewport.getBoundingClientRect = () => new DOMRect(80, 40, size.width + 15, size.height + 12);
  viewport.scrollLeft = 50;
  viewport.scrollTop = 20;
  const rect = (x: number, y: number, w: number, h: number) =>
    new DOMRect(80 + x - viewport.scrollLeft, 40 + y - viewport.scrollTop, w, h);
  pane.getBoundingClientRect = () => rect(280, 160, width, height);
  const cursor = vi.fn<() => DOMRect | undefined>(() => rect(530, 320, 10, 18));
  let notify!: () => void;
  const disconnect = vi.fn();
  vi.stubGlobal("ResizeObserver", class {
    constructor(callback: () => void) { notify = callback; }
    observe(element: Element) { expect(element).toBe(viewport); }
    disconnect = disconnect;
  });
  const stop = observePaneResize(viewport, pane, cursor);
  notify();
  const resize = (width: number, height: number) => {
    size = { width, height };
    notify();
  };
  const offsets = () => [viewport.scrollLeft, viewport.scrollTop];
  return { viewport, pane, rect, cursor, resize, offsets, stop, disconnect };
}

describe("revealing a cursor inside an oversized split", () => {
  it("uses the available space inside each edge of the selected pane", () => {
    const { viewport, pane, rect, offsets } = watchPane(900, 600);
    revealPaneOutput(viewport, pane, rect(1170, 742, 10, 18));
    expect(offsets()).toEqual([580, 360]);
    revealPaneOutput(viewport, pane, rect(280, 160, 10, 18));
    expect(offsets()).toEqual([280, 160]);
    revealPaneOutput(viewport, pane, rect(300, 240, 10, 18));
    expect(offsets()).toEqual([280, 160]);
  });
});

describe("resizing a shared terminal viewport", () => {
  it("keeps a visible split in view by just the newly clipped amount on each axis", () => {
    const { resize, offsets, stop, disconnect } = watchPane();
    resize(440, 400);
    expect(offsets()).toEqual([160, 20]);
    resize(440, 300);
    expect(offsets()).toEqual([160, 100]);
    stop?.();
    expect(disconnect).toHaveBeenCalledOnce();
  });

  it("follows the cursor only on the axis where the pane no longer fits", () => {
    const { resize, offsets } = watchPane();
    resize(280, 300);
    expect(offsets()).toEqual([260, 100]);
  });

  it("keeps the live cell visible in an already oversized pane without centering it", () => {
    const { resize, offsets } = watchPane(800, 520);
    resize(440, 260);
    expect(offsets()).toEqual([100, 78]);
  });

  it("respects manual panning away from the live cell", () => {
    const { viewport, resize, offsets } = watchPane(800, 520);
    viewport.scrollLeft = 570;
    viewport.scrollTop = 360;
    resize(440, 260);
    expect(offsets()).toEqual([570, 360]);
  });

  it("leaves the viewport alone during growth, while hidden or when reviewing scrollback", () => {
    const { cursor, resize, offsets } = watchPane();
    resize(600, 400);
    resize(660, 460);
    expect(offsets()).toEqual([50, 20]);
    expect(cursor).not.toHaveBeenCalled();
    cursor.mockReturnValue(undefined);
    resize(440, 300);
    expect(offsets()).toEqual([50, 20]);
    cursor.mockReset();
    resize(0, 0);
    resize(360, 200);
    expect(offsets()).toEqual([50, 20]);
    expect(cursor).not.toHaveBeenCalled();
  });
});
