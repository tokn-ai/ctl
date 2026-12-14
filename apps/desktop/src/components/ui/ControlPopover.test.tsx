// @vitest-environment jsdom
import { createRef } from "react";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ControlPopover, type ControlPopoverHandle } from "./ControlPopover";

afterEach(cleanup);

describe("control popover", () => {
  it("pages inside an open command group and leaves other popovers alone", async () => {
    const user = userEvent.setup();
    const execute = vi.fn();
    render(<>
      <ControlPopover label="Actions" arrow_navigation close_on_select>
        <button>First</button><button disabled>Disabled</button><button onClick={execute}>Last</button>
      </ControlPopover>
      <ControlPopover label="Settings"><input /></ControlPopover>
    </>);
    const trigger = screen.getByRole("button", { name: "Actions" });
    expect(fireEvent.keyDown(trigger, { key: "PageDown" })).toBe(true);
    await user.click(trigger);
    await user.keyboard("{PageDown}");
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Last" }));
    await user.keyboard("{PageUp}");
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "First" }));
    expect(execute).not.toHaveBeenCalled();
    await user.keyboard("{PageDown}{Enter}");
    expect(execute).toHaveBeenCalledOnce();
    await user.click(screen.getByRole("button", { name: "Settings" }));
    const field = screen.getByRole("textbox");
    field.focus();
    expect(fireEvent.keyDown(field, { key: "PageDown" })).toBe(true);
    expect(document.activeElement).toBe(field);
  });

  it("releases held buttons on blur and lets a fresh press through after a missed keyup", () => {
    render(<ControlPopover label="Pane" close_on_select><button>Copy</button></ControlPopover>);
    const trigger = screen.getByRole("button", { name: "Pane" });
    const enter = { key: "Enter", code: "Enter" };
    fireEvent.click(trigger);
    const copy = screen.getByRole("button", { name: "Copy" });
    fireEvent.keyDown(copy, enter);
    fireEvent.click(copy);
    expect(fireEvent.keyDown(document.body, { ...enter, repeat: true })).toBe(false);
    expect(fireEvent.keyDown(document.body, enter)).toBe(true);
    expect(fireEvent.keyDown(document.body, { ...enter, repeat: true })).toBe(true);
    fireEvent.keyDown(trigger, enter);
    fireEvent.blur(window);
    expect(fireEvent.keyDown(document.body, { ...enter, repeat: true })).toBe(true);
  });

  it("leaves text input and IME composition alone", () => {
    render(<ControlPopover label="Pane"><input /></ControlPopover>);
    const trigger = screen.getByRole("button");
    fireEvent.click(trigger);
    const field = screen.getByRole("textbox");
    const space = { key: " ", code: "Space" };
    fireEvent.keyDown(field, space);
    expect(fireEvent.keyDown(field, { ...space, repeat: true })).toBe(true);
    fireEvent.keyDown(trigger, { ...space, isComposing: true });
    expect(fireEvent.keyDown(field, { ...space, repeat: true })).toBe(true);
  });

  it("starts on the group after a click, then wraps among available actions without invoking any", async () => {
    const user = userEvent.setup();
    const action = vi.fn();
    render(<ControlPopover label="Actions" arrow_navigation>
      <button disabled>Not ready</button>
      <button onClick={action}>First</button>
      <button hidden>Hidden</button>
      <div inert><button>Inert</button></div>
      <button onClick={action}>Last</button>
    </ControlPopover>);
    const trigger = screen.getByRole("button", { name: "Actions" });
    // A pointer click in WebKit can leave focus on the document.
    fireEvent.click(trigger, { detail: 1 });
    await user.keyboard("{Enter}");
    expect(document.activeElement).toBe(screen.getByRole("group"));
    await user.keyboard("{ArrowUp}");
    expect(document.activeElement).toBe(screen.getByText("Last"));
    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(screen.getByText("First"));
    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(screen.getByText("Last"));
    await user.keyboard("{Home}");
    expect(document.activeElement).toBe(screen.getByText("First"));
    await user.keyboard("{End}");
    expect(document.activeElement).toBe(screen.getByText("Last"));
    await user.keyboard("{Escape}");
    expect(document.activeElement).toBe(trigger);
    expect(action).not.toHaveBeenCalled();
  });

  it("opens at either end from the keyboard, ignores modified arrows and returns to the trigger", async () => {
    const user = userEvent.setup();
    const resume = vi.fn();
    render(<ControlPopover label="Actions" arrow_navigation on_pointer_resume={resume}>
      <button>First</button><button>Last</button>
    </ControlPopover>);
    const trigger = screen.getByRole("button", { name: "Actions" });
    trigger.focus();
    await user.keyboard("{ArrowDown}");
    const first = screen.getByText("First");
    expect(document.activeElement).toBe(first);
    expect(fireEvent.keyDown(first, { key: "ArrowDown", ctrlKey: true })).toBe(true);
    expect(document.activeElement).toBe(first);
    await user.keyboard("{Escape}{ArrowUp}");
    expect(document.activeElement).toBe(screen.getByText("Last"));
    await user.keyboard("{Escape}{Enter}{Escape}");
    expect(document.activeElement).toBe(trigger);
    expect(resume).not.toHaveBeenCalled();
  });

  it("uses the opening focus destination when a pointer closes the trigger", async () => {
    const user = userEvent.setup();
    const ref = createRef<ControlPopoverHandle>();
    const pointer = vi.fn();
    const command = vi.fn();
    render(<ControlPopover label="Details" ref={ref} on_pointer_resume={pointer}>Live</ControlPopover>);
    const trigger = screen.getByRole("button", { name: "Details" });
    trigger.focus();
    await user.keyboard("{Enter}");
    await user.click(trigger);
    expect(document.activeElement).toBe(trigger);
    expect(pointer).not.toHaveBeenCalled();
    act(() => ref.current!.open(command));
    await user.click(trigger);
    expect(command).toHaveBeenCalledOnce();
    expect(pointer).not.toHaveBeenCalled();
    // WebKit can dispatch the second click without focusing the trigger.
    await user.click(trigger);
    fireEvent.click(trigger, { detail: 1 });
    expect(pointer).toHaveBeenCalledOnce();
    expect(command).toHaveBeenCalledOnce();
    expect(screen.queryByRole("group")).toBeNull();
  });

  it("keeps focus on the trigger when the keyboard closes a pointer-opened popover", async () => {
    const user = userEvent.setup();
    const resume = vi.fn();
    render(<ControlPopover label="Layout" on_pointer_resume={resume}>Live</ControlPopover>);
    const trigger = screen.getByRole("button", { name: "Layout" });
    await user.click(trigger);
    await user.tab({ shift: true });
    expect(document.activeElement).toBe(trigger);
    await user.keyboard("{Enter}");
    expect(screen.queryByRole("group")).toBeNull();
    expect(document.activeElement).toBe(trigger);
    expect(resume).not.toHaveBeenCalled();
  });

  it("falls back to the trigger when the pane disappears during a pointer visit", async () => {
    const user = userEvent.setup();
    const resume = vi.fn();
    const { rerender } = render(<ControlPopover label="Details" on_pointer_resume={resume}>Live</ControlPopover>);
    const trigger = screen.getByRole("button", { name: "Details" });
    await user.click(trigger);
    rerender(<ControlPopover label="Details">Disconnected</ControlPopover>);
    await user.keyboard("{Escape}");
    expect(document.activeElement).toBe(trigger);
    expect(resume).not.toHaveBeenCalled();
  });

  it("keeps Escape and arrows reachable when the focused action becomes disabled", async () => {
    const user = userEvent.setup();
    const content = (disabled: boolean) => <ControlPopover label="Actions" arrow_navigation>
      <button disabled={disabled}>Split</button><button>Next</button>
    </ControlPopover>;
    const { rerender } = render(content(false));
    const trigger = screen.getByRole("button", { name: "Actions" });
    trigger.focus();
    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(screen.getByText("Split"));
    rerender(content(true));
    expect(document.activeElement).toBe(screen.getByRole("group"));
    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(screen.getByText("Next"));
    await user.keyboard("{Escape}");
    expect(document.activeElement).toBe(trigger);
  });

  it("keeps native arrow handling in settings and allows Tab to leave", async () => {
    const user = userEvent.setup();
    render(<><ControlPopover label="Settings" close_on_select>
      <select aria-label="Language"><option>English</option></select>
      <button>More</button>
    </ControlPopover><button>Outside</button></>);
    await user.click(screen.getByRole("button", { name: "Settings" }));
    await user.tab();
    const select = screen.getByRole("combobox");
    expect(document.activeElement).toBe(select);
    expect(fireEvent.keyDown(select, { key: "ArrowDown" })).toBe(true);
    expect(document.activeElement).toBe(select);
    await user.tab();
    await user.tab();
    expect(document.activeElement).toBe(screen.getByText("Outside"));
    expect(screen.queryByRole("group")).toBeNull();
  });

  it("closes a navigation menu after invoking a labeled action", async () => {
    const user = userEvent.setup();
    const action = vi.fn();
    render(<ControlPopover label="Settings" placement="right" close_on_select><button onClick={action}>Credentials</button></ControlPopover>);
    expect(screen.queryByRole("button", { name: "Credentials" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Settings" }));
    await user.click(screen.getByRole("button", { name: "Credentials" }));
    expect(action).toHaveBeenCalledOnce();
    expect(screen.queryByRole("group", { name: "Settings" })).toBeNull();
  });

  it("keeps actions out of the tab order until opened, and returns focus on Escape", async () => {
    const user = userEvent.setup();
    const action = vi.fn();
    render(<ControlPopover label="Layout"><button onClick={action}>Release resize</button></ControlPopover>);
    expect(screen.queryByRole("button", { name: "Release resize" })).toBeNull();
    const trigger = screen.getByRole("button", { name: "Layout" });
    await user.click(trigger);
    await user.tab();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Release resize" }));
    await user.keyboard("{Escape}");
    expect(document.activeElement).toBe(trigger);
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    expect(action).not.toHaveBeenCalled();
  });

  it("tabs through available actions in both directions and lets focus leave a command popover", async () => {
    const user = userEvent.setup();
    const ref = createRef<ControlPopoverHandle>();
    const resume = vi.fn();
    render(<>
      <ControlPopover label="Details" ref={ref}>
        <button disabled>Unavailable</button>
        <button>First</button>
        <button hidden>Hidden</button>
        <button>Last</button>
      </ControlPopover>
      <button>Outside</button>
    </>);
    act(() => ref.current!.open(resume));
    expect(document.activeElement).toBe(screen.getByRole("group", { name: "Details" }));
    await user.tab();
    expect(document.activeElement).toBe(screen.getByText("First"));
    await user.tab();
    expect(document.activeElement).toBe(screen.getByText("Last"));
    await user.tab({ shift: true });
    expect(document.activeElement).toBe(screen.getByText("First"));
    await user.tab();
    await user.tab();
    expect(document.activeElement).toBe(screen.getByText("Outside"));
    expect(screen.queryByRole("group", { name: "Details" })).toBeNull();
    expect(resume).not.toHaveBeenCalled();
  });

  it("dismisses on outside focus without consuming that interaction", async () => {
    const user = userEvent.setup();
    const action = vi.fn();
    const resume = vi.fn();
    render(<>
      <ControlPopover label="Layout" on_pointer_resume={resume}><button>Resize</button></ControlPopover>
      <button onClick={action}>Other action</button>
    </>);
    await user.click(screen.getByRole("button", { name: "Layout" }));
    const other = screen.getByRole("button", { name: "Other action" });
    await user.click(other);
    expect(screen.queryByRole("group", { name: "Layout" })).toBeNull();
    expect(document.activeElement).toBe(other);
    expect(resume).not.toHaveBeenCalled();
    expect(action).toHaveBeenCalledOnce();
  });
});
