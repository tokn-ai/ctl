// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { initialAttachmentState, resizeControlNotice } from "../../features/attachment/attachmentState";
import { TerminalAppearanceProvider } from "../../features/terminal/TerminalAppearanceContext";
import { TerminalControls } from "./TerminalControls";

afterEach(cleanup);
const session = { target: { kind: "local" as const }, session_id: "session", name: "shell", status: "running" as const,
  terminal_size: { columns: 80, rows: 24, pixel_width: null, pixel_height: null }, next_sequence: "0" };
function props() {
  return { state: { ...initialAttachmentState(), phase: "attached" as const, session }, resize_control_status: "available" as const,
    live_grid_size: session.terminal_size, viewport_mode: "fixed" as const, onSelectViewportMode: vi.fn(), onRequestResizeControl: vi.fn(),
  };
}

describe("terminal toolbar resize controls", () => {
  describe("local appearance", () => {
    const size_key = "ctmux.desktop.terminal_text_size";
    const dim_key = "ctmux.desktop.dim_inactive_panes";
    const button = (name: string) => screen.getByRole<HTMLButtonElement>("button", { name });
    const dim = () => screen.getByRole<HTMLInputElement>("checkbox", { name: "Dim text in inactive panes" });
    function open(actions = props()) {
      const view = render(<TerminalAppearanceProvider><TerminalControls {...actions} /></TerminalAppearanceProvider>);
      fireEvent.click(screen.getByRole("button", { name: /^Layout/ }));
      return view;
    }
    afterEach(() => {
      vi.unstubAllGlobals();
      localStorage.removeItem(size_key);
      localStorage.removeItem(dim_key);
    });

    it("remembers dimming independently of text size and shared resize controls", () => {
      localStorage.setItem(size_key, "15");
      const actions = props();
      const view = open(actions);
      expect(dim().checked).toBe(false);
      fireEvent.click(dim());
      expect(dim().checked).toBe(true);
      expect(localStorage.getItem(dim_key)).toBe("true");
      view.unmount();

      open(actions);
      expect(dim().checked).toBe(true);
      fireEvent.click(dim());
      expect(dim().checked).toBe(false);
      expect(localStorage.getItem(dim_key)).toBeNull();
      expect(localStorage.getItem(size_key)).toBe("15");
      expect(screen.getByText("15 px")).toBeTruthy();
      expect(actions.onSelectViewportMode).not.toHaveBeenCalled();
      expect(actions.onRequestResizeControl).not.toHaveBeenCalled();
    });

    it.each(["false", "1", "TRUE"])("leaves dimming off for %s", (stored) => {
      localStorage.setItem(dim_key, stored);
      open();
      expect(dim().checked).toBe(false);
    });

    it("persists the local preference without taking resize control or closing Layout", () => {
      const actions = props();
      const view = open(actions);
      fireEvent.click(button("Increase Terminal Text Size"));
      expect(screen.getByText("14 px")).toBeTruthy();
      expect(actions.onSelectViewportMode).not.toHaveBeenCalled();
      expect(actions.onRequestResizeControl).not.toHaveBeenCalled();
      view.unmount();

      open();
      expect(screen.getByText("14 px")).toBeTruthy();
      fireEvent.click(button("Reset Terminal Text Size"));
      expect(screen.getByText("13 px")).toBeTruthy();
      expect(localStorage.getItem(size_key)).toBeNull();
    });

    it("fits the fixed grid locally and routes text size changes through the fitted size", () => {
      localStorage.setItem(size_key, "15");
      const actions = props();
      const toggle = vi.fn();
      const adjust = vi.fn();
      const layout = (enabled: boolean) => (
        <TerminalAppearanceProvider>
          <TerminalControls {...actions} viewport_mode={enabled ? "scale" : "fixed"} grid_fit={{ enabled, can_shrink: true, size: enabled ? 11 : 15, clipped: false, toggle, adjust }} />
        </TerminalAppearanceProvider>
      );
      const view = render(layout(false));
      fireEvent.click(screen.getByRole("button", { name: /^Layout/ }));
      fireEvent.click(screen.getByRole("button", { name: "Scale", pressed: false }));
      expect(actions.onSelectViewportMode).toHaveBeenCalledExactlyOnceWith("scale");
      view.rerender(layout(true));
      expect(screen.getByRole("button", { name: "Scale", pressed: true })).toBeTruthy();
      expect(button("Reset Terminal Text Size").textContent).toBe("11 px");
      fireEvent.click(button("Increase Terminal Text Size"));
      fireEvent.click(button("Decrease Terminal Text Size"));
      fireEvent.click(button("Reset Terminal Text Size"));
      expect(adjust.mock.calls).toEqual([["increase"], ["decrease"], ["reset"]]);
      expect(localStorage.getItem(size_key)).toBe("15");
      fireEvent.click(button("Fixed"));
      expect(actions.onSelectViewportMode.mock.calls).toEqual([["scale"], ["fixed"]]);
      expect(toggle).not.toHaveBeenCalled();
      expect(actions.onRequestResizeControl).not.toHaveBeenCalled();
    });

    it.each([[true, true], [true, false], [false, true], [false, false]])(
      "warns only when fitted text still clips (enabled %s, clipped %s)", (enabled, clipped) => {
        const actions = { ...props(), grid_fit: { enabled, can_shrink: false, clipped, size: 8, toggle: vi.fn(), adjust: vi.fn() } };
        open(actions);
        const warning = screen.queryByText("Minimum text size reached. Scroll to see the rest.");
        expect(Boolean(warning)).toBe(enabled && clipped);
      },
    );

    it.each(["7", "33", "14.5", "NaN"])("ignores an invalid size of %s", (stored) => {
      localStorage.setItem(size_key, stored);
      open();
      expect(screen.getByText("13 px")).toBeTruthy();
    });

    it.each([[9, "Decrease", 8], [31, "Increase", 32]] as const)("stops at the size limit from %s px", (start, action, limit) => {
      localStorage.setItem(size_key, String(start));
      open();
      const control = button(`${action} Terminal Text Size`);
      fireEvent.click(control);
      expect(control.disabled).toBe(true);
      expect(screen.getByText(`${limit} px`)).toBeTruthy();
    });

    it("keeps working when storage is unavailable", () => {
      vi.stubGlobal("localStorage", undefined);
      open();
      fireEvent.click(dim());
      fireEvent.click(button("Decrease Terminal Text Size"));
      expect(dim().checked).toBe(true);
      expect(screen.getByText("12 px")).toBeTruthy();
    });
  });

  it("leaves disconnected-session recovery in the session banner", () => {
    const actions = props();
    render(<TerminalControls {...actions} state={{ ...actions.state, phase: "error" }} />);
    expect(screen.queryByRole("button", { name: "Reconnect" })).toBeNull();
  });
  it("keeps layout feedback with its controls and leaves unrelated session notices out", () => {
    const actions = props();
    const mounted = render(<TerminalControls {...actions} state={{ ...actions.state, message_kind: "layout", message: "Take resize control." }} />);
    expect(screen.getByRole("status").textContent).toBe("Layout needs attention");
    fireEvent.click(screen.getByRole("button", { name: /^Layout/ }));
    expect(screen.getByText("Take resize control.")).toBeTruthy();
    mounted.rerender(<TerminalControls {...actions} state={{ ...actions.state, message_kind: null, message: "Unrelated session warning" }} />);
    expect(screen.queryByText("Unrelated session warning")).toBeNull();
    expect(screen.queryByText("Layout needs attention")).toBeNull();
  });

  it("offers manual resize control independently from fixed canvas size", () => {
    const actions = props();
    render(<TerminalControls {...actions} />);
    fireEvent.click(screen.getByRole("button", { name: /^Layout/ }));
    expect(screen.getByLabelText("Resize control status").textContent).toBe("Available");
    expect(screen.getByText("80 × 24").title).toBe("80 columns by 24 rows");
    expect(screen.getByRole("button", { name: "Fixed", pressed: true })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Take resize control" }));
    expect(actions.onRequestResizeControl).toHaveBeenCalledExactlyOnceWith(true);
    expect(actions.onSelectViewportMode).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Resize" }));
    expect(actions.onSelectViewportMode).toHaveBeenCalledExactlyOnceWith("resize");
  });

  it("lets the user keep Scale explicitly while waiting for resize ownership", () => {
    const actions = props();
    render(<TerminalControls {...actions} viewport_mode="scale" state={{ ...actions.state, resize_with_window: true }} />);
    fireEvent.click(screen.getByRole("button", { name: /^Layout/ }));
    fireEvent.click(screen.getByRole("button", { name: "Scale", pressed: true }));
    expect(actions.onSelectViewportMode).toHaveBeenCalledExactlyOnceWith("scale");
    expect(actions.onRequestResizeControl).not.toHaveBeenCalled();
  });

  it("shows the aggregate local owner while leaving auto resizing off", () => {
    const actions = props();
    render(<TerminalControls {...actions} resize_control_status="owned" />);
    fireEvent.click(screen.getByRole("button", { name: /^Layout/ }));
    expect(screen.getByLabelText("Resize control status").textContent).toBe("Owned here");
    expect(screen.getByRole("button", { name: "Fixed", pressed: true })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Resize", pressed: false })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Release resize control" }));
    expect(actions.onRequestResizeControl).toHaveBeenCalledExactlyOnceWith(false);
    expect(actions.onSelectViewportMode).not.toHaveBeenCalled();
  });

  it("stops auto resizing with its own control while retaining manual resize ownership", () => {
    const actions = props();
    render(<TerminalControls {...actions} resize_control_status="owned" viewport_mode="resize" state={{ ...actions.state, resize_with_window: true }} />);
    fireEvent.click(screen.getByRole("button", { name: /^Layout/ }));
    expect(screen.getByRole("button", { name: "Resize", pressed: true })).toBeTruthy();
    expect(actions.onSelectViewportMode).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Fixed", pressed: false }));
    expect(actions.onSelectViewportMode).toHaveBeenCalledExactlyOnceWith("fixed");
    expect(actions.onRequestResizeControl).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Release resize control" })).toBeTruthy();
  });

  it("updates the whole grid while open and clears stale dimensions on disconnect", () => {
    const actions = props();
    const state = { ...actions.state, resize_with_window: true };
    const view = render(<TerminalControls {...actions} state={state} live_grid_size={null} />);
    fireEvent.click(screen.getByRole("button", { name: /^Layout/ }));
    expect(screen.queryByText("80 × 24")).toBeNull();
    expect(screen.getByLabelText("Resize control status").textContent).toBe("Waiting for control");
    view.rerender(<TerminalControls {...actions} state={state} resize_control_status="owned"
      live_grid_size={{ ...session.terminal_size, columns: 160 }} />);
    expect(screen.getByText("160 × 24")).toBeTruthy();
    view.rerender(<TerminalControls {...actions} state={{ ...state, phase: "disconnected" }} live_grid_size={null} />);
    expect(screen.queryByText("160 × 24")).toBeNull();
    expect(screen.queryByText("80 × 24")).toBeNull();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Resize" }).disabled).toBe(true);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Increase Terminal Text Size" }).disabled).toBe(false);
  });

  it("allows an ordinary acquire to refresh held state while explaining that the current owner must release", () => {
    const actions = props();
    const view = render(<TerminalControls {...actions} resize_control_status="held_elsewhere" />);
    fireEvent.click(screen.getByRole("button", { name: /^Layout/ }));
    expect(screen.getByLabelText("Resize control status").textContent).toBe("Held elsewhere");
    const take = screen.getByRole("button", { name: "Take resize control", description: /current owner must release/ });
    expect(take.hasAttribute("disabled")).toBe(false);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Resize" }).disabled).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Scale" }));
    expect(actions.onSelectViewportMode).toHaveBeenCalledExactlyOnceWith("scale");
    expect(screen.getByText(/current owner must release/).id).toBe(take.getAttribute("aria-describedby"));
    expect(actions.onRequestResizeControl).not.toHaveBeenCalled();
    fireEvent.click(take);
    expect(actions.onRequestResizeControl).toHaveBeenCalledExactlyOnceWith(true);
    view.rerender(<TerminalControls {...actions} resize_control_status="available" />);
    expect(screen.queryByText(/current owner must release/)).toBeNull();
    expect(take.hasAttribute("aria-describedby")).toBe(false);
  });

  it("shows one ownership explanation and preserves unrelated layout errors", () => {
    const actions = props();
    const state = { ...actions.state, message_kind: "layout" as const, message: resizeControlNotice(true) };
    const view = render(<TerminalControls {...actions} resize_control_status="held_elsewhere" state={state} />);
    fireEvent.click(screen.getByRole("button", { name: /^Layout/ }));
    expect(screen.getByText(/current owner must release/)).toBeTruthy();
    expect(screen.queryByText(/Another attachment holds/)).toBeNull();
    expect(screen.queryByText("Layout needs attention")).toBeNull();
    view.rerender(<TerminalControls {...actions} resize_control_status="held_elsewhere"
      state={{ ...state, message: "Could not update the grid." }} />);
    expect(screen.getByText("Could not update the grid.")).toBeTruthy();
    expect(screen.getByText("Layout needs attention")).toBeTruthy();
  });
});
