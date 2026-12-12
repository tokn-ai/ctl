// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { LatestOutputButton } from "./LatestOutputButton";

afterEach(cleanup);

describe("LatestOutputButton", () => {
  it("offers one return action and announces fresh output without moving focus", () => {
    const on_return = vi.fn();
    const mounted = render(<LatestOutputButton new_output={false} on_return={on_return} />);
    const button = screen.getByRole("button", { name: "Return to latest output" });
    const status = screen.getByRole("status");
    expect(button.textContent).toBe("Latest output");
    expect(status.textContent).toBe("");
    button.focus();

    mounted.rerender(<LatestOutputButton new_output on_return={on_return} />);
    expect(screen.getByRole("button", { name: "New output. Return to latest output" })).toBe(button);
    expect(button.textContent).toBe("New output");
    expect(document.activeElement).toBe(button);
    expect(status.textContent).toBe("New output");
    expect(on_return).not.toHaveBeenCalled();
  });

  it("dispatches the same action by keyboard or pointer without submitting a form", async () => {
    const on_return = vi.fn();
    const on_submit = vi.fn();
    render(<form onSubmit={on_submit}><LatestOutputButton new_output on_return={on_return} /></form>);
    const button = screen.getByRole("button", { name: /Return to latest output/ });
    const user = userEvent.setup();
    await user.tab();
    expect(document.activeElement).toBe(button);
    await user.keyboard("{Enter}");
    await user.click(button);
    expect(on_return).toHaveBeenCalledTimes(2);
    expect(on_submit).not.toHaveBeenCalled();
  });
});
