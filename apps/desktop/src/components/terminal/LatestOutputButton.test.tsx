// @vitest-environment jsdom
import { act, cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { LatestOutputButton } from "./LatestOutputButton";

afterEach(cleanup);

function review(rows = 0) {
  const listeners = new Set<() => void>();
  return {
    getReviewDistance: () => rows,
    subscribeReviewDistance: (listener: () => void) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    scroll(next: number) {
      rows = next;
      listeners.forEach((listener) => listener());
    },
  };
}

describe("LatestOutputButton", () => {
  it("updates the distance without announcing every scroll or changing the action", () => {
    const renderer = review(1);
    const on_return = vi.fn();
    const mounted = render(<LatestOutputButton renderer={renderer} new_output={false} on_return={on_return} />);
    const button = screen.getByRole("button", { name: "Return to latest output" });
    button.focus();
    expect(button.title).toBe("Return to latest output");
    expect(button.textContent).toBe("1 row");
    act(() => renderer.scroll(1250));
    expect(button.textContent).toBe("1,250 rows");
    expect(button.getAttribute("aria-description")).toBe("1,250 rows");
    expect(screen.getByRole("status").textContent).toBe("");
    expect(document.activeElement).toBe(button);

    const other = review(8);
    mounted.rerender(<LatestOutputButton renderer={other} new_output={false} on_return={on_return} />);
    act(() => renderer.scroll(3));
    expect(button.textContent).toBe("8 rows");
    mounted.rerender(<LatestOutputButton renderer={other} new_output on_return={on_return} />);
    expect(button.textContent).toBe("New output");
    expect(button.hasAttribute("aria-description")).toBe(false);
    expect(screen.getByRole("status").textContent).toBe("New output");
    expect(on_return).not.toHaveBeenCalled();
  });

  it("offers one return action and announces fresh output without moving focus", () => {
    const on_return = vi.fn();
    const renderer = review();
    const mounted = render(<LatestOutputButton renderer={renderer} new_output={false} on_return={on_return} />);
    const button = screen.getByRole("button", { name: "Return to latest output" });
    const status = screen.getByRole("status");
    expect(button.textContent).toBe("Latest output");
    expect(status.textContent).toBe("");
    button.focus();

    mounted.rerender(<LatestOutputButton renderer={renderer} new_output on_return={on_return} />);
    expect(screen.getByRole("button", { name: "New output. Return to latest output" })).toBe(button);
    expect(button.textContent).toBe("New output");
    expect(document.activeElement).toBe(button);
    expect(status.textContent).toBe("New output");
    expect(on_return).not.toHaveBeenCalled();
  });

  it("dispatches the same action by keyboard or pointer without submitting a form", async () => {
    const on_return = vi.fn();
    const on_submit = vi.fn();
    render(<form onSubmit={on_submit}><LatestOutputButton renderer={review()} new_output on_return={on_return} /></form>);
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
