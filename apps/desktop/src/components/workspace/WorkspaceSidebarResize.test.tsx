// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { WorkspaceSidebar } from "./WorkspaceSidebar";

function sidebar(hidden = false) {
  return <WorkspaceSidebar hidden={hidden} selected="sessions" onSelect={vi.fn()}
    sessions={null} tasks={null} ports={null} vpn={null} />;
}

function resizeWindow(width: number) {
  vi.stubGlobal("innerWidth", width);
  fireEvent(window, new Event("resize"));
}

function handle() {
  return screen.getByRole("separator", { name: "Resize sidebar" });
}

function expectWidth(width: number) {
  expect(handle().getAttribute("aria-valuenow")).toBe(String(width));
  const panel = screen.getByRole("complementary", { name: "Workspace navigation" });
  expect(panel.style.width).toBe(`${width}px`);
}

function startDrag() {
  const divider = handle();
  const release = vi.fn();
  Object.assign(divider, {
    setPointerCapture: vi.fn(),
    hasPointerCapture: () => true,
    releasePointerCapture: release,
  });
  fireEvent.pointerDown(divider, { pointerId: 1, isPrimary: true, button: 0, clientX: 269 });
  fireEvent.pointerMove(divider, { pointerId: 1, clientX: 325 });
  return { divider, release };
}

afterEach(() => {
  cleanup();
  window.localStorage.clear();
  vi.unstubAllGlobals();
});

describe("workspace sidebar resizing", () => {
  it("offers a focusable vertical separator only while the sidebar is visible", () => {
    resizeWindow(1280);
    const panel = render(sidebar());
    expect(handle().tabIndex).toBe(0);
    expect(handle().getAttribute("aria-controls")).toBe("workspace-sidebar");
    expect(handle().getAttribute("aria-orientation")).toBe("vertical");
    expect(handle().getAttribute("aria-valuemin")).toBe("248");
    expect(handle().getAttribute("aria-valuemax")).toBe("560");
    expectWidth(272);
    panel.rerender(sidebar(true));
    expect(screen.queryByRole("separator")).toBeNull();
  });

  it("steps by 16 pixels and clamps keyboard movement at both limits", async () => {
    const user = userEvent.setup();
    resizeWindow(1280);
    render(sidebar());
    handle().focus();
    await user.keyboard("{ArrowRight}");
    expectWidth(288);
    await user.keyboard("{ArrowLeft}");
    expectWidth(272);
    await user.keyboard("{Home}{ArrowLeft}");
    expectWidth(248);
    await user.keyboard("{End}{ArrowRight}");
    expectWidth(560);
    expect(document.activeElement).toBe(handle());
  });

  it("previews a drag without reflowing the terminal and commits the final pointer delta", () => {
    resizeWindow(1280);
    render(sidebar());
    const { divider, release } = startDrag();
    fireEvent.pointerCancel(divider, { pointerId: 2 });
    expect(divider.getAttribute("aria-valuenow")).toBe("328");
    expect(screen.getByRole("complementary").style.width).toBe("272px");
    expect(window.localStorage.length).toBe(0);
    fireEvent.pointerUp(divider, { pointerId: 1, clientX: 355 });
    expectWidth(358);
    expect(release).toHaveBeenCalledWith(1);
  });

  it.each(["Escape", "blur", "cancel", "hide"])("abandons a drag on %s without saving the preview", (reason) => {
    resizeWindow(1280);
    const panel = render(sidebar());
    const { divider, release } = startDrag();
    if (reason === "Escape") fireEvent.keyDown(window, { key: "Escape" });
    if (reason === "blur") fireEvent(window, new Event("blur"));
    if (reason === "cancel") fireEvent.pointerCancel(divider, { pointerId: 1 });
    if (reason === "hide") {
      panel.rerender(sidebar(true));
      panel.rerender(sidebar());
    }
    fireEvent.pointerUp(divider, { pointerId: 1, clientX: 325 });
    expect(release).toHaveBeenCalledWith(1);
    expectWidth(272);
    expect(window.localStorage.length).toBe(0);
  });

  it("restores the saved width after a temporary window constraint, even across remounts", () => {
    resizeWindow(1280);
    const first = render(sidebar());
    fireEvent.keyDown(handle(), { key: "End" });
    fireEvent.keyDown(handle(), { key: "ArrowLeft" });
    expectWidth(544);
    resizeWindow(801);
    expect(handle().getAttribute("aria-valuemax")).toBe("400");
    expectWidth(400);
    first.unmount();

    render(sidebar());
    expectWidth(400);
    resizeWindow(1280);
    expectWidth(544);
  });

  it("resets to responsive defaults with Enter or a double click and forgets the saved width", () => {
    resizeWindow(820);
    const first = render(sidebar());
    expectWidth(248);
    fireEvent.keyDown(handle(), { key: "End" });
    expectWidth(410);
    fireEvent.keyDown(handle(), { key: "Enter" });
    expectWidth(248);
    resizeWindow(821);
    expectWidth(272);
    fireEvent.keyDown(handle(), { key: "ArrowRight" });
    expectWidth(288);
    fireEvent.doubleClick(handle());
    expectWidth(272);
    first.unmount();

    resizeWindow(820);
    render(sidebar());
    expectWidth(248);
  });
});
