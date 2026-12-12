// @vitest-environment jsdom
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { FIND_REVEAL_EVENT } from "../../features/terminal/terminalFind";
import { PaneOverlays } from "./PaneOverlays";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function renderPane() {
  const viewport = document.createElement("div");
  const pane = document.createElement("div");
  pane.className = "view-pane";
  viewport.append(pane);
  const size = { width: 400, height: 200 };
  Object.defineProperties(viewport, {
    clientWidth: { get: () => size.width },
    clientHeight: { get: () => size.height },
    scrollWidth: { get: () => Math.max(size.width, 860) },
    scrollHeight: { get: () => Math.max(size.height, 530) },
  });
  // The scrollbar area contributes to the bounding rect, not to the visible canvas.
  viewport.getBoundingClientRect = () => new DOMRect(50, 20, size.width + 15, size.height + 12);
  pane.getBoundingClientRect = () => new DOMRect(
    50 + parseFloat(pane.style.left) - viewport.scrollLeft, 50 - viewport.scrollTop, 800, 500,
  );
  pane.style.left = "60px";
  let resize!: () => void;
  const disconnect = vi.fn();
  const observe = vi.fn();
  vi.stubGlobal("ResizeObserver", class {
    constructor(callback: () => void) { resize = callback; }
    observe = observe;
    disconnect = disconnect;
  });
  const { unmount } = render(
    <PaneOverlays viewport={viewport} finding>
      <div className="terminal-find-bar" />
    </PaneOverlays>,
    { container: pane },
  );
  const layer = pane.querySelector<HTMLElement>(".pane-overlays")!;
  const hit = document.createElement("span");
  hit.className = "terminal-find-current";
  pane.append(hit);
  const reveal = () => hit.dispatchEvent(new Event(FIND_REVEAL_EVENT, { bubbles: true }));
  return { viewport, pane, layer, hit, size, reveal, resize, observe, disconnect, unmount };
}

describe("terminal pane overlays", () => {
  it("tracks the visible part of an offset split through scrolling, resizing and divider moves", async () => {
    const { viewport, pane, layer, size, resize, observe, disconnect, unmount } = renderPane();
    expect(layer.style.inset).toBe("0px 460px 330px 0px");
    expect(observe).toHaveBeenCalledWith(viewport);
    expect(observe).toHaveBeenCalledWith(pane);
    viewport.scrollLeft = 125;
    viewport.scrollTop = 75;
    fireEvent.scroll(viewport);
    expect(layer.style.inset).toBe("45px 335px 255px 65px");
    size.width = 500;
    size.height = 300;
    resize();
    expect(layer.style.inset).toBe("45px 235px 155px 65px");
    pane.style.left = "100px";
    await waitFor(() => expect(layer.style.inset).toBe("45px 275px 155px 25px"));

    unmount();
    expect(disconnect).toHaveBeenCalledOnce();
    viewport.scrollLeft = 0;
    fireEvent.scroll(viewport);
    expect(layer.style.inset).toBe("45px 275px 155px 25px");
  });

  it("reveals a selected result on both axes and leaves manual scrolling alone until another reveal", () => {
    const { viewport, hit, reveal, resize, unmount } = renderPane();
    hit.getBoundingClientRect = () => new DOMRect(640 - viewport.scrollLeft, 370 - viewport.scrollTop, 20, 16);
    reveal();
    const visible = hit.getBoundingClientRect();
    expect(visible.left).toBeGreaterThanOrEqual(50);
    expect(visible.right).toBeLessThanOrEqual(450);
    expect(visible.top).toBeGreaterThanOrEqual(20);
    expect(visible.bottom).toBeLessThanOrEqual(220);

    viewport.scrollLeft = 10;
    viewport.scrollTop = 20;
    fireEvent.scroll(viewport);
    resize();
    expect([viewport.scrollLeft, viewport.scrollTop]).toEqual([10, 20]);
    reveal();
    expect(hit.getBoundingClientRect().left).toBe(visible.left);
    expect(hit.getBoundingClientRect().top).toBe(visible.top);
    unmount();
    viewport.scrollLeft = 0;
    viewport.scrollTop = 0;
    reveal();
    expect([viewport.scrollLeft, viewport.scrollTop]).toEqual([0, 0]);
  });

  it("moves the Find controls away from a visible result without scrolling the terminal", () => {
    const { viewport, hit, layer, reveal } = renderPane();
    const bar = layer.querySelector<HTMLElement>(".terminal-find-bar")!;
    layer.getBoundingClientRect = () => new DOMRect(110, 50, 340, 170);
    bar.getBoundingClientRect = () => new DOMRect(150, 50, 270, 35);
    hit.getBoundingClientRect = () => new DOMRect(210, 60, 40, 16);
    reveal();
    expect(layer.dataset.avoid).toBe("top");
    expect([viewport.scrollLeft, viewport.scrollTop]).toEqual([0, 0]);
  });

  it("keeps a selected result in sight when the window shrinks", () => {
    const { viewport, hit, size, reveal, resize } = renderPane();
    hit.getBoundingClientRect = () => new DOMRect(395 - viewport.scrollLeft, 180 - viewport.scrollTop, 40, 16);
    reveal();
    expect([viewport.scrollLeft, viewport.scrollTop]).toEqual([0, 0]);
    size.width = 240;
    size.height = 120;
    resize();
    expect(hit.getBoundingClientRect().right).toBeLessThanOrEqual(290);
    expect(hit.getBoundingClientRect().bottom).toBeLessThanOrEqual(140);

    size.width = 900;
    size.height = 600;
    viewport.scrollLeft = viewport.scrollTop = 0;
    fireEvent.scroll(viewport);
    resize();
    size.width = 240;
    size.height = 120;
    resize();
    expect(hit.getBoundingClientRect().right).toBeLessThanOrEqual(290);
    expect(hit.getBoundingClientRect().bottom).toBeLessThanOrEqual(140);
  });
});
